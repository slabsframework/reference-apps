use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;
use std::time::{Duration, Instant};

use super::_helpers::{
    check_result_row, format_expected_status, load_latency_buckets, parse_monitor_auth_header,
    render_latency_chart, resolve_open_incidents_in_tx, status_matches, TimeWindow,
    TimeWindowBounds,
};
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
        .summary("Run an immediate SSRF-safe HTTP check for a monitor")
}

#[derive(Debug, sqlx::FromRow)]
struct MonitorTarget {
    id: String,
    name: String,
    url: String,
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
        "SELECT id, name, url, method, expected_status, auth_header_enc FROM monitors WHERE id = ?",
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

    let started = Instant::now();
    let mut req = if monitor.method.eq_ignore_ascii_case("HEAD") {
        ctx.http_client().head(&monitor.url)
    } else {
        ctx.http_client().get(&monitor.url)
    }
    .header("user-agent", "BeaconProbes/1.0")
    .timeout(Duration::from_secs(5));

    if let Some(ref auth_val) = decrypted_auth {
        if let Ok((h_name, h_val)) = parse_monitor_auth_header(auth_val) {
            req = req.header(h_name, h_val);
        }
    }

    let (status, status_code, error_message) = match req.send().await {
        Ok(resp) => {
            let code = i64::from(resp.status().as_u16());
            if status_matches(code, monitor.expected_status) {
                ("up".to_string(), Some(code), None)
            } else {
                (
                    "degraded".to_string(),
                    Some(code),
                    Some(format!(
                        "expected HTTP {}, got HTTP {code}",
                        format_expected_status(monitor.expected_status)
                    )),
                )
            }
        }
        Err(err) => {
            let sanitized = redact::redact_text(&err.to_string());
            let msg: String = sanitized.chars().take(256).collect();
            ("down".to_string(), None, Some(msg))
        }
    };

    let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let check_id = id::new("chk");
    let now = ctx.clock.now_rfc3339();
    let probe_outcome = match status.as_str() {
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

    let (open_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM status_incidents WHERE monitor_id = ? AND status != 'resolved'",
    )
    .bind(&monitor.id)
    .fetch_one(&mut *tx)
    .await?;

    let probe_transition = apply_monitor_probe(
        MonitorSnapshot {
            status: MonitorStatus::parse(&previous_status),
            consecutive_failures: current_failures,
            enabled: current_enabled != 0,
            has_open_incident: open_count > 0,
            in_maintenance: false,
        },
        probe_outcome,
    );
    let persisted_status = probe_transition.next_status.as_str();

    sqlx::query(
        "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, error_message, checked_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&check_id)
    .bind(&monitor.id)
    .bind(persisted_status)
    .bind(status_code)
    .bind(latency_ms)
    .bind(&error_message)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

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

    if probe_transition.incident_effect == MonitorIncidentEffect::AutoResolveOpenIncidents {
        let code_note = status_code
            .map(|c| format!("HTTP {c}"))
            .unwrap_or_else(|| "OK".to_string());
        resolve_open_incidents_in_tx(
            &ctx,
            &mut tx,
            &monitor.id,
            &monitor.name,
            &format!("Manual check succeeded ({code_note} in {latency_ms} ms)."),
            &now,
        )
        .await?;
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
            "status": persisted_status,
            "status_code": status_code,
            "latency_ms": latency_ms,
            "checked_at": now,
        }),
    );

    if htmx::is_htmx(&headers) {
        let bounds = TimeWindowBounds::resolve(ctx.clock.now(), window, None);
        let chart = load_latency_buckets(ctx.db.reader(), &monitor.id, &bounds).await?;
        let detail = error_message.as_deref().unwrap_or("OK");
        let frag = maud! {
            div class="bc-panel px-4 py-3 flex flex-wrap items-center justify-between gap-2 text-sm" {
                div class="flex items-center gap-2.5" {
                    (status_badge(persisted_status))
                    span {
                        @if let Some(code) = status_code { "HTTP " (code) " · " }
                        (latency_ms) " ms"
                    }
                }
                span class="text-xs text-muted-foreground" { (format_timestamp(&now)) }
            }
            span id="monitor-current-status" hx-swap-oob="outerHTML" { (status_badge(persisted_status)) }
            (render_latency_chart(&monitor.id, &bounds, &chart, true))
            table hidden {
                tbody id="monitor-checks-tbody" hx-swap-oob="afterbegin" {
                    (check_result_row(&now, persisted_status, status_code, latency_ms, detail))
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
        &Flash::info(format!("Checked {} ({latency_ms} ms).", monitor.name)),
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
