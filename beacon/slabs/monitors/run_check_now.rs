use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::parse_monitor_auth_header;
use crate::discovered_slabs::_incident_state::{
    apply, apply_monitor_probe, IncidentCommand, IncidentSideEffect, IncidentSnapshot,
    IncidentStatus, MonitorIncidentEffect, MonitorSnapshot, MonitorStatus, ProbeOutcome,
};
use crate::discovered_slabs::_limits::try_begin_manual_check;
use crate::discovered_slabs::_organizations::{
    load_current_organization, webhook_scope_for_org, STATUS_REALTIME_TOPIC,
    STATUS_SUMMARY_CACHE_KEY,
};
use std::time::{Duration, Instant};

use super::_helpers::{
    build_monitor_href, check_result_row, load_latency_buckets, render_latency_chart, TimeWindow,
    TimeWindowBounds,
};
use crate::discovered_slabs::_layout::{format_timestamp, status_badge};

pub fn slab() -> SlabDef {
    SlabDef::post("/monitors/{monitor_id}/check", handle)
        .name("monitors.run_check_now")
        .summary("Execute an immediate SSRF-safe HTTP check for a monitor")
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

#[derive(Debug, sqlx::FromRow)]
struct OpenIncidentRow {
    id: String,
    title: String,
    status: String,
    version: i64,
    acknowledged_at: Option<String>,
    resolved_at: Option<String>,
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
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    let window = TimeWindow::from_query(query.window.as_deref());

    // slabs:allow-unscoped: current organization membership resolved before the query
    let monitor: MonitorTarget = sqlx::query_as(
        "SELECT id, name, url, method, expected_status, auth_header_enc \
         FROM monitors \
         WHERE id = ? AND organization_id = ?",
    )
    .bind(&monitor_id)
    .bind(&org.id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("monitor not found"))?;

    ctx.rate_limit
        .check_in("run_check_mon", &monitor.id, 1, 15)?;
    ctx.rate_limit.check_in("run_check_org", &org.id, 10, 300)?;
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
    .header(
        "user-agent",
        "BeaconUptimeMonitor/0.1 (+https://github.com/slabsframework/slabs)",
    )
    .timeout(Duration::from_secs(5));

    if let Some(ref auth_val) = decrypted_auth {
        if let Ok((h_name, h_val)) = parse_monitor_auth_header(auth_val) {
            req = req.header(h_name, h_val);
        }
    }

    let (status, status_code, error_message) = match req.send().await {
        Ok(resp) => {
            let code = i64::from(resp.status().as_u16());
            if code == monitor.expected_status {
                ("up".to_string(), Some(code), None)
            } else {
                (
                    "degraded".to_string(),
                    Some(code),
                    Some(format!(
                        "expected HTTP {}, got HTTP {code}",
                        monitor.expected_status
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
    // Re-read current monitor state inside BEGIN IMMEDIATE so concurrent scheduled checks
    // or heartbeats cannot lose consecutive_failures updates or strand open incidents.
    let current_monitor: Option<(String, i64, i64)> = sqlx::query_as(
        "SELECT status, consecutive_failures, enabled FROM monitors WHERE id = ? AND organization_id = ?",
    )
    .bind(&monitor.id)
    .bind(&org.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((previous_status, current_failures, current_enabled)) = current_monitor else {
        return Err(SlabError::not_found("monitor not found"));
    };

    let open_incidents: Vec<OpenIncidentRow> = sqlx::query_as(
        "SELECT id, title, status, version, acknowledged_at, resolved_at \
         FROM status_incidents \
         WHERE monitor_id = ? \
           AND status IN ('investigating', 'identified', 'monitoring')",
    )
    .bind(&monitor.id)
    .fetch_all(&mut *tx)
    .await?;

    let probe_transition = apply_monitor_probe(
        MonitorSnapshot {
            status: MonitorStatus::parse(&previous_status),
            consecutive_failures: current_failures,
            enabled: current_enabled != 0,
            has_open_incident: !open_incidents.is_empty(),
        },
        probe_outcome,
    );
    let persisted_status = probe_transition.next_status.as_str();
    let consecutive_failures = probe_transition.next_consecutive_failures;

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
         SET status = ?, last_status_code = ?, last_latency_ms = ?, last_checked_at = ?, \
             consecutive_failures = ?, updated_at = ? \
         WHERE id = ? AND organization_id = ?",
    )
    .bind(persisted_status)
    .bind(status_code)
    .bind(latency_ms)
    .bind(&now)
    .bind(consecutive_failures)
    .bind(&now)
    .bind(&monitor.id)
    .bind(&org.id)
    .execute(&mut *tx)
    .await?;

    if probe_transition.incident_effect == MonitorIncidentEffect::AutoResolveOpenIncidents {
        for inc in open_incidents {
            let Some(inc_status) = IncidentStatus::parse(&inc.status) else {
                continue;
            };
            let transition = apply(
                IncidentSnapshot {
                    status: inc_status,
                    version: inc.version,
                    acknowledged: inc.acknowledged_at.is_some(),
                    resolved_at_set: inc.resolved_at.is_some(),
                    escalated: false,
                },
                IncidentCommand::AutoResolve,
            )
            .map_err(|_| SlabError::internal("auto-resolve transition failed unexpectedly"))?;

            if !transition.persist_incident {
                continue;
            }

            sqlx::query(
                "UPDATE status_incidents \
                 SET status = ?, \
                     resolved_at = ?, \
                     version = ?, \
                     updated_at = ? \
                 WHERE id = ? AND version = ?",
            )
            .bind(transition.next.status.as_str())
            .bind(&now)
            .bind(transition.next.version)
            .bind(&now)
            .bind(&inc.id)
            .bind(inc.version)
            .execute(&mut *tx)
            .await?;

            if transition.side_effect == Some(IncidentSideEffect::DispatchResolvedWebhook) {
                ctx.webhooks
                    .dispatch_in_tx(
                        &mut tx,
                        webhook_scope_for_org(&org.id),
                        "incident.resolved",
                        &serde_json::json!({
                            "incident_id": inc.id,
                            "monitor_id": monitor.id,
                            "monitor_name": monitor.name,
                            "title": inc.title,
                            "resolved_at": now,
                        }),
                    )
                    .await?;
            }
        }
    }

    tx.commit().await?;

    let scoped = ctx.scoped(&org.id);
    if let Err(err) = scoped.cache.delete(STATUS_SUMMARY_CACHE_KEY).await {
        tracing::warn!(
            error = %err,
            monitor_id = %monitor.id,
            "failed to invalidate status summary cache"
        );
    }

    let event_payload = serde_json::json!({
        "kind": "probe",
        "monitor_id": monitor.id,
        "monitor_name": monitor.name,
        "url": monitor.url,
        "status": status,
        "status_code": status_code,
        "latency_ms": latency_ms,
        "checked_at": now,
    })
    .to_string();
    let _subscribers =
        scoped
            .realtime
            .publish_text(STATUS_REALTIME_TOPIC, "status_update", event_payload);

    if htmx::is_htmx(&headers) {
        let bounds = TimeWindowBounds::resolve(ctx.clock.now(), window, None);
        let chart = load_latency_buckets(ctx.db.reader(), &monitor.id, &bounds).await?;

        let fragment = maud! {
            div class="alert" role="status" {
                section class="flex flex-wrap items-center justify-between gap-3 text-sm" {
                    div class="flex flex-wrap items-center gap-2" {
                        (status_badge(&status))
                        span class="font-mono" { (latency_ms) " ms" }
                        @if let Some(code) = status_code {
                            span class="text-muted-foreground font-mono" { "HTTP " (code) }
                        }
                        @if let Some(ref err_msg) = error_message {
                            span class="text-muted-foreground" { (err_msg) }
                        }
                    }
                    span class="text-xs text-muted-foreground" { (format_timestamp(&now)) }
                }
            }
            span id="monitor-status-badge" hx-swap-oob="outerHTML" {
                (status_badge(&status))
            }
            p id="monitor-last-latency" class="bc-metric-value" hx-swap-oob="outerHTML" {
                (latency_ms) " ms"
            }
            p id="monitor-failures" class="bc-metric-value" hx-swap-oob="outerHTML" {
                (consecutive_failures)
            }
            p id="monitor-last-checked" class="text-xs text-muted-foreground empty:hidden" hx-swap-oob="outerHTML" {
                "Last checked "
                (format_timestamp(&now))
                @if let Some(code) = status_code {
                    " (HTTP " (code) ")"
                }
            }
            (render_latency_chart(&monitor.id, &bounds, &chart, true))
            p id="monitor-checks-empty" class="text-sm text-muted-foreground py-4 text-center hidden" hx-swap-oob="outerHTML" {
                "No checks recorded in the " (bounds.window.recent_phrase()) ". Click \"Run check now\" to run one now."
            }
            table {
                tbody hx-swap-oob="afterbegin:#monitor-checks-tbody" {
                    (check_result_row(
                        &now,
                        &status,
                        status_code,
                        latency_ms,
                        error_message.as_deref().unwrap_or("OK"),
                    ))
                }
            }
        };
        return Ok((StatusCode::OK, fragment).into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        &build_monitor_href(&monitor.id, window, None, None, None),
        &Flash::info(format!("Check completed: {status} ({latency_ms} ms)")),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };

    #[tokio::test]
    async fn blocked_or_unreachable_target_records_down_result_cleanly() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        let monitor_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Local Refused', 'local-refused', 'https://localhost/health', 'GET', 200, 60, \
             1.0, 'pending', 0, 1, 'usr_1', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let req = Request::builder()
            .method(Method::POST)
            .uri(format!("/monitors/{monitor_id}/check?window=4h"))
            .header(header::COOKIE, &cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let resp = app.request(req).await;
        resp.assert_ok()
            .assert_contains("Outage")
            .assert_contains("bc-check-when")
            .assert_contains("hx-swap-oob=\"afterbegin:#monitor-checks-tbody\"")
            .assert_contains("class=\"sparkline-axis\"")
            .assert_contains("aria-label=\"Previous 4 hours\"")
            .assert_contains("aria-label=\"Next 4 hours\"");

        let (mon_status, failures): (String, i64) =
            sqlx::query_as("SELECT status, consecutive_failures FROM monitors WHERE id = ?")
                .bind(&monitor_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(mon_status, "down");
        assert_eq!(failures, 1);

        let (chk_status, err_msg): (String, Option<String>) = sqlx::query_as(
            "SELECT status, error_message FROM check_results WHERE monitor_id = ? ORDER BY id DESC LIMIT 1",
        )
        .bind(&monitor_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(chk_status, "down");
        assert!(err_msg.is_some());
    }

    #[tokio::test]
    async fn missing_monitor_returns_404_and_unauthenticated_returns_401() {
        let app = crate::test_app().await;
        let req = Request::builder()
            .method(Method::POST)
            .uri("/monitors/mon_missing/check")
            .body(Body::empty())
            .unwrap();
        app.request(req).await.assert_unauthorized();

        let cookie = app.acting_as("usr_1", "member").await;
        app.post_empty_with_cookie("/monitors/mon_missing/check", &cookie)
            .await
            .assert_not_found();
    }

    #[tokio::test]
    async fn enforces_per_monitor_cooldown_on_manual_checks() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        let monitor_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Cooldown Test', 'cooldown-test', 'https://localhost/health', 'GET', 200, 60, \
             1.0, 'pending', 0, 1, 'usr_1', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let uri = format!("/monitors/{monitor_id}/check");
        app.post_empty_with_cookie(&uri, &cookie)
            .await
            .assert_redirect(&format!("/monitors/{monitor_id}"));

        let second = app.post_empty_with_cookie(&uri, &cookie).await;
        assert_eq!(second.status, StatusCode::TOO_MANY_REQUESTS);

        app.advance_time(Duration::from_secs(16));
        app.post_empty_with_cookie(&uri, &cookie)
            .await
            .assert_redirect(&format!("/monitors/{monitor_id}"));
    }
}
