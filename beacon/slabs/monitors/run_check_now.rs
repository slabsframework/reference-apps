use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::{
    check_result_row, clear_open_incidents_recovery_in_tx, is_in_active_maintenance,
    load_latency_buckets, load_status_summary, open_incident_recovery_state_in_tx,
    record_daily_uptime_in_tx, render_latency_chart, render_status_summary,
    resolve_open_incidents_in_tx, TimeWindow, TimeWindowBounds,
};
use super::_probes::{run_probe, ProbeSpec, ProbeType};
use crate::discovered_slabs::_incident_state::{
    apply_monitor_probe, MonitorIncidentEffect, MonitorSnapshot, MonitorStatus, ProbeOutcome,
};
use crate::discovered_slabs::_layout::{format_timestamp, status_badge};
use crate::discovered_slabs::_limits::{
    try_begin_manual_check, STATUS_REALTIME_TOPIC, STATUS_SUMMARY_CACHE_KEY,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/monitors/{monitor_id}/check", handle)
        .name("monitors.run_check_now")
        .summary("Run an immediate SSRF-safe check for a monitor")
}

#[derive(Debug, sqlx::FromRow)]
struct MonitorTarget {
    id: String,
    name: String,
    url: String,
    probe_type: String,
    method: String,
    expected_status: i64,
    auth_header_enc: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct MonitorWindowQuery {
    window: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(monitor_id): Path<String>,
    SlabQuery(query): SlabQuery<MonitorWindowQuery>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let window = TimeWindow::from_query(query.window.as_deref());

    // slabs:allow-unscoped: single-tenant flat team where all teammates manage monitors
    let monitor: MonitorTarget = sqlx::query_as(
        "SELECT id, name, url, probe_type, method, expected_status, auth_header_enc FROM monitors WHERE id = ?",
    )
    .bind(&monitor_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("Monitor not found."))?;

    ctx.rate_limit
        .check_in("run_check_mon", &monitor.id, 1, 15)?;
    ctx.rate_limit
        .check_in("run_check_user", &session.user_id, 20, 300)?;
    let _check_guard = try_begin_manual_check(&ctx, &monitor.id)?;

    let decrypted_auth = match monitor.auth_header_enc.as_deref() {
        Some(enc) => Some(ctx.auth.decrypt_str("monitor_auth", enc)?),
        None => None,
    };

    let probe_kind = ProbeType::parse(&monitor.probe_type);
    let probe = run_probe(
        &ctx,
        ProbeSpec {
            probe_type: probe_kind,
            target: &monitor.url,
            method: &monitor.method,
            expected_status: monitor.expected_status,
            auth_header_raw: decrypted_auth.as_deref(),
            failure_status_on_mismatch: "degraded",
        },
    )
    .await;
    let status = probe.status;
    let status_code = probe.status_code;
    let error_message = probe.error_message;
    let response_snippet = probe.response_snippet;
    let latency_ms = probe.latency_ms;

    let check_id = id::new("chk");
    let now_dt = ctx.clock.now();
    let now = format_rfc3339(now_dt);
    let probe_outcome = match status {
        "up" => ProbeOutcome::ManualUp,
        "degraded" => ProbeOutcome::ManualDegraded,
        _ => ProbeOutcome::ManualDown,
    };

    let mut tx = ctx.db.begin().await?;
    let current_monitor: Option<(String, i64, i64)> =
        sqlx::query_as("SELECT status, consecutive_failures, enabled FROM monitors WHERE id = ?")
            .bind(&monitor.id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((previous_status, current_failures, current_enabled)) = current_monitor else {
        return Err(SlabError::not_found("Monitor not found."));
    };

    let (has_open_incident, _) =
        open_incident_recovery_state_in_tx(&mut tx, &monitor.id, now_dt).await?;
    let in_maintenance = is_in_active_maintenance(&mut tx, &monitor.id, now_dt).await?;

    let probe_transition = apply_monitor_probe(
        MonitorSnapshot {
            status: MonitorStatus::parse(&previous_status),
            consecutive_failures: current_failures,
            enabled: current_enabled != 0,
            has_open_incident,
            in_maintenance,
            recovery_ready: true,
        },
        probe_outcome,
    );
    let persisted_status = probe_transition.next_status.as_str();

    sqlx::query(
        "INSERT INTO check_results \
         (id, monitor_id, status, status_code, latency_ms, error_message, response_snippet, checked_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&check_id)
    .bind(&monitor.id)
    .bind(persisted_status)
    .bind(status_code)
    .bind(latency_ms)
    .bind(&error_message)
    .bind(&response_snippet)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    record_daily_uptime_in_tx(&mut tx, &monitor.id, persisted_status == "up", &now).await?;

    sqlx::query(
        "UPDATE monitors \
         SET status = ?, last_status_code = ?, last_latency_ms = ?, \
             last_checked_at = ?, consecutive_failures = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(persisted_status)
    .bind(status_code)
    .bind(latency_ms)
    .bind(&now)
    .bind(probe_transition.next_consecutive_failures)
    .bind(&now)
    .bind(&monitor.id)
    .execute(&mut *tx)
    .await?;

    match probe_transition.incident_effect {
        MonitorIncidentEffect::AutoResolveOpenIncidents => {
            let code_note = status_code
                .map(|c| format!("{} {c}", probe_kind.code_prefix()))
                .unwrap_or_else(|| "OK".to_string());
            resolve_open_incidents_in_tx(
                &ctx,
                &mut tx,
                &monitor.id,
                &monitor.name,
                &format!("Manual check returned {code_note} in {latency_ms} ms."),
                &now,
            )
            .await?;
        }
        MonitorIncidentEffect::ClearRecovery => {
            clear_open_incidents_recovery_in_tx(&mut tx, &monitor.id).await?;
        }
        _ => {}
    }

    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    ctx.realtime.publish_json(
        STATUS_REALTIME_TOPIC,
        "status_update",
        &serde_json::json!({
            "kind": "probe",
            "monitor_id": monitor.id,
            "monitor_name": monitor.name,
            "probe_type": probe_kind.as_str(),
            "status": persisted_status,
            "status_code": status_code,
            "latency_ms": latency_ms,
            "checked_at": now,
        }),
    );

    if htmx::is_htmx(&headers) {
        let bounds = TimeWindowBounds::resolve(ctx.clock.now(), window, None);
        let chart = load_latency_buckets(ctx.db.reader(), &monitor.id, &bounds).await?;
        let (enabled, created_at): (i64, String) =
            sqlx::query_as("SELECT enabled, created_at FROM monitors WHERE id = ?")
                .bind(&monitor.id)
                .fetch_one(ctx.db.reader())
                .await?;
        let summary = load_status_summary(
            ctx.db.reader(),
            &monitor.id,
            persisted_status,
            enabled != 0,
            &created_at,
            ctx.clock.now(),
        )
        .await?;
        let detail = error_message.as_deref().unwrap_or("OK");
        let frag = maud! {
            div class="bc-panel px-4 py-3 flex flex-wrap items-center justify-between gap-2 text-sm" {
                div class="flex items-center gap-2.5" {
                    (status_badge(persisted_status))
                    span {
                        @if let Some(code) = status_code { (probe_kind.code_prefix()) " " (code) " · " }
                        (latency_ms) " ms"
                    }
                }
                span class="text-xs text-muted-foreground" { (format_timestamp(&now)) }
            }
            span id="monitor-current-status" hx-swap-oob="outerHTML" { (status_badge(persisted_status)) }
            (render_status_summary(&summary, true))
            (render_latency_chart(&monitor.id, &bounds, &chart, true))
            table hidden {
                tbody id="monitor-checks-tbody" hx-swap-oob="afterbegin" {
                    (check_result_row(&now, persisted_status, status_code, latency_ms, detail, response_snippet.as_deref()))
                }
            }
        };
        return Ok((StatusCode::OK, frag).into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        &crate::routes::monitors::show_monitor(&monitor.id),
        &Flash::info(format!("Checked {} in {latency_ms} ms.", monitor.name)),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn requires_authentication_for_manual_check() {
        let app = crate::test_app().await;
        app.post_form("/monitors/mon_missing/check", "")
            .await
            .assert_unauthorized();
    }
}
