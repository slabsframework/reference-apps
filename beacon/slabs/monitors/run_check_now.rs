use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use std::time::{Duration, Instant};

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
    consecutive_failures: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(monitor_id): Path<String>,
) -> SlabResult<Response> {
    let _session = ctx.auth.require_session(&jar).await?;

    // slabs:allow-unscoped: shared team resource
    let monitor: MonitorTarget = sqlx::query_as(
        "SELECT id, name, url, method, expected_status, auth_header_enc, consecutive_failures \
         FROM monitors \
         WHERE id = ?",
    )
    .bind(&monitor_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("monitor not found"))?;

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
        "BeaconUptimeMonitor/0.1 (+https://github.com/sogamoso/slabs)",
    )
    .timeout(Duration::from_secs(10));

    if let Some(ref auth_val) = decrypted_auth {
        req = req.header("authorization", auth_val);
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
    let consecutive_failures = if status == "up" {
        0
    } else {
        monitor.consecutive_failures.saturating_add(1)
    };
    let check_id = id::new("chk");
    let now = ctx.clock.now_rfc3339();

    let mut tx = ctx.db.begin().await?;
    sqlx::query(
        "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, error_message, checked_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&check_id)
    .bind(&monitor.id)
    .bind(&status)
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
         WHERE id = ?",
    )
    .bind(&status)
    .bind(status_code)
    .bind(latency_ms)
    .bind(&now)
    .bind(consecutive_failures)
    .bind(&now)
    .bind(&monitor.id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    if let Err(err) = ctx.cache.delete("beacon:status_summary").await {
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
    let _subscribers = ctx
        .realtime
        .publish_text("status:global", "status_update", event_payload);

    if htmx::is_htmx(&headers) {
        let recent: Vec<(String, i64, String)> = sqlx::query_as(
            "SELECT status, latency_ms, checked_at
             FROM check_results
             WHERE monitor_id = ?
             ORDER BY id DESC
             LIMIT 20",
        )
        .bind(&monitor.id)
        .fetch_all(ctx.db.reader())
        .await?;
        let max_latency = recent
            .iter()
            .map(|(_, ms, _)| *ms)
            .max()
            .unwrap_or(1)
            .max(1);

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
            div id="monitor-latency-chart" class="rounded-lg border border-border bg-background/60 p-3 overflow-x-auto" hx-swap-oob="outerHTML" {
                div class="sparkline-grid" aria-label="Latency sparkline" {
                    @for (pt_status, pt_ms, pt_at) in recent.iter().rev() {
                        @let pct = (((*pt_ms).max(0) * 100) / max_latency).clamp(12, 100);
                        @let height_cls = match pct {
                            0..=20 => "spark-h-1",
                            21..=32 => "spark-h-2",
                            33..=45 => "spark-h-3",
                            46..=58 => "spark-h-4",
                            59..=70 => "spark-h-5",
                            71..=82 => "spark-h-6",
                            83..=92 => "spark-h-7",
                            _ => "spark-h-8",
                        };
                        @let tone_cls = match pt_status.as_str() {
                            "up" => "uptime-bar-up",
                            "degraded" => "uptime-bar-degraded",
                            _ => "uptime-bar-down",
                        };
                        @let bar_cls = format!("sparkline-col {tone_cls} {height_cls}");
                        div
                            class=(bar_cls)
                            title=(format!("{pt_at} · {pt_ms} ms ({pt_status})"))
                        {}
                    }
                }
            }
            p id="monitor-checks-empty" class="text-sm text-muted-foreground py-4 text-center hidden" hx-swap-oob="outerHTML" {
                "No checks recorded yet. Click \"Run check now\" to run one now."
            }
            table {
                tbody hx-swap-oob="afterbegin:#monitor-checks-tbody" {
                    tr {
                        td class="text-xs whitespace-nowrap" { (format_timestamp(&now)) }
                        td { (status_badge(&status)) }
                        td class="font-mono" {
                            @if let Some(code) = status_code {
                                (code)
                            } @else {
                                "N/A"
                            }
                        }
                        td class="font-mono whitespace-nowrap" { (latency_ms) " ms" }
                        td class="text-xs text-muted-foreground" {
                            (error_message.as_deref().unwrap_or("OK"))
                        }
                    }
                }
            }
        };
        return Ok((StatusCode::OK, fragment).into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        &crate::routes::monitors::show_monitor(&monitor.id),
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
            .uri(format!("/monitors/{monitor_id}/check"))
            .header(header::COOKIE, &cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let resp = app.request(req).await;
        resp.assert_ok().assert_contains("Outage");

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
}
