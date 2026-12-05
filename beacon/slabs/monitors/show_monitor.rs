use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

use super::_helpers::{paused_badge, toggle_monitor_form};
use crate::discovered_slabs::_layout::{
    format_timestamp, load_brand, resolve_theme, shell_themed, status_badge,
    take_one_time_heartbeat_secret,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/monitors/{monitor_id}", handle)
        .name("monitors.show")
        .summary("Show monitor configuration, latency sparkline data, and check history")
}

#[derive(Debug, sqlx::FromRow)]
struct MonitorDetail {
    id: String,
    name: String,
    slug: String,
    url: String,
    method: String,
    expected_status: i64,
    interval_secs: i64,
    has_auth_header: i64,
    status: String,
    last_status_code: Option<i64>,
    last_latency_ms: Option<i64>,
    last_checked_at: Option<String>,
    consecutive_failures: i64,
    enabled: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct CheckResultRow {
    id: String,
    status: String,
    status_code: Option<i64>,
    latency_ms: i64,
    error_message: Option<String>,
    checked_at: String,
}

#[derive(Debug, Serialize)]
struct LatencyPoint {
    checked_at: String,
    latency_ms: i64,
    status: String,
    status_code: Option<i64>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(monitor_id): Path<String>,
    SlabQuery(pagination): SlabQuery<Pagination>,
) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;

    // slabs:allow-unscoped: shared team resource
    let monitor: MonitorDetail = sqlx::query_as(
        "SELECT id, name, slug, url, method, expected_status, interval_secs, \
                (auth_header_enc IS NOT NULL) AS has_auth_header, \
                status, last_status_code, last_latency_ms, last_checked_at, \
                consecutive_failures, enabled \
         FROM monitors \
         WHERE id = ?",
    )
    .bind(&monitor_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("monitor not found"))?;

    let page_limit = pagination.clamped_limit(20, 100);
    let fetch_limit = pagination.fetch_limit(20, 100);
    let limit_usize = usize::try_from(page_limit).unwrap_or(20);

    let rows: Vec<CheckResultRow> = sqlx::query_as(
        "SELECT id, status, status_code, latency_ms, error_message, checked_at \
         FROM check_results \
         WHERE monitor_id = ? AND (? IS NULL OR id < ?) \
         ORDER BY id DESC \
         LIMIT ?",
    )
    .bind(&monitor.id)
    .bind(&pagination.cursor)
    .bind(&pagination.cursor)
    .bind(fetch_limit)
    .fetch_all(ctx.db.reader())
    .await?;

    let page = CursorPage::from_rows(rows, limit_usize, |r| r.id.clone());

    let latency_points: Vec<LatencyPoint> = page
        .items
        .iter()
        .rev()
        .map(|r| LatencyPoint {
            checked_at: r.checked_at.clone(),
            latency_ms: r.latency_ms,
            status: r.status.clone(),
            status_code: r.status_code,
        })
        .collect();
    let latency_script = json_script("monitor-latency-data", &latency_points)?;

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let (jar, one_time_hb_secret) = take_one_time_heartbeat_secret(&ctx, jar, &monitor.id);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand(&ctx).await;
    let heartbeat_path = crate::routes::webhooks::receive_heartbeat(&monitor.id);
    let next_href = page.next_cursor.as_ref().map(|cur| {
        format!(
            "{}?cursor={cur}",
            crate::routes::monitors::show_monitor(&monitor.id)
        )
    });

    let max_latency = latency_points
        .iter()
        .map(|p| p.latency_ms)
        .max()
        .unwrap_or(1)
        .max(1);

    let body = maud! {
        div class="flex flex-wrap items-start justify-between gap-4" {
            div class="space-y-1 min-w-0" {
                div class="flex flex-wrap items-center gap-2.5" {
                    a href=(crate::routes::monitors::list_monitors()) class="text-sm text-muted-foreground hover:text-foreground" {
                        "Monitors"
                    }
                    span class="text-muted-foreground" { "/" }
                    h1 class="text-2xl font-semibold tracking-[-0.025em] break-words" { (monitor.name) }
                    span id="monitor-status-badge" { (status_badge(&monitor.status)) }
                    (paused_badge(&monitor.id, monitor.enabled, false))
                }
                p class="text-sm font-mono text-muted-foreground break-all" {
                    (monitor.method) " " (monitor.url)
                }
            }
            div class="flex flex-wrap items-center gap-2" {
                a href=(crate::routes::status::visit_monitor(&monitor.slug))
                    target="_blank"
                    rel="noopener noreferrer"
                    class="btn-outline btn-sm"
                {
                    "Open endpoint"
                }
                (toggle_monitor_form(&monitor.id, monitor.enabled, Some("show")))
                button type="button"
                    class="btn btn-sm"
                    hx-post=(crate::routes::monitors::run_check_now(&monitor.id))
                    hx-target="#latest-check-result"
                    hx-swap="innerHTML"
                { "Run check now" }
            }
        }

        @if let Some(ref hb_secret) = one_time_hb_secret {
            section id="one-time-heartbeat-secret" class="bc-secret-banner space-y-2.5" role="status" aria-live="polite" {
                div class="flex flex-wrap items-center justify-between gap-2" {
                    p class="text-sm font-semibold text-foreground" {
                        "Save your one-time heartbeat secret"
                    }
                    span class="status-pill pill-up" { "Shown once" }
                }
                p class="text-xs text-muted-foreground" {
                    "Use this secret to sign inbound heartbeat requests to "
                    code class="font-mono" translate="no" { "POST " (heartbeat_path) }
                    ". It will not be shown again after you leave or refresh this page."
                }
                div class="flex flex-wrap items-center gap-2" {
                    code class="flex-1 min-w-0 rounded-md bg-background border border-border px-2.5 py-1.5 text-xs font-mono break-all select-all" translate="no" {
                        (hb_secret)
                    }
                    button type="button" class="btn-outline btn-sm" data-copy-text=(hb_secret) {
                        "Copy secret"
                    }
                }
            }
        }

        div id="latest-check-result" role="status" aria-live="polite" class="empty:hidden" {}

        section class="bc-metrics-bar-4" aria-label="Monitor telemetry" {
            div class="bc-metric-cell" {
                p class="bc-metric-label" { "Expected status" }
                p class="bc-metric-value" { "HTTP " (monitor.expected_status) }
            }
            div class="bc-metric-cell" {
                p class="bc-metric-label" { "Last latency" }
                p id="monitor-last-latency" class="bc-metric-value" {
                    @if let Some(ms) = monitor.last_latency_ms {
                        (ms) " ms"
                    } @else {
                        "N/A"
                    }
                }
            }
            div class="bc-metric-cell" {
                p class="bc-metric-label" { "Check interval" }
                p class="bc-metric-value" { (monitor.interval_secs) "s" }
            }
            div class="bc-metric-cell" {
                p class="bc-metric-label" { "Consecutive failures" }
                p id="monitor-failures" class="bc-metric-value" { (monitor.consecutive_failures) }
            }
        }

        section class="card" {
            header {
                h2 class="text-base font-semibold tracking-[-0.015em]" { "Authentication and heartbeat push" }
            }
            section class="space-y-3 text-sm" {
                div class="flex flex-wrap items-center justify-between gap-2" {
                    span class="text-muted-foreground" { "Authorization header" }
                    @if monitor.has_auth_header != 0 {
                        span class="status-pill pill-violet" { "Encrypted at rest" }
                    } @else {
                        span class="status-pill pill-pending" { "None" }
                    }
                }
                div class="space-y-1" {
                    p class="text-muted-foreground" { "Inbound heartbeat endpoint" }
                    code class="block rounded bg-muted px-3 py-2 text-xs font-mono break-all" translate="no" {
                        "POST " (heartbeat_path)
                    }
                }
                p id="monitor-last-checked" class="text-xs text-muted-foreground empty:hidden" {
                    @if let Some(ref checked) = monitor.last_checked_at {
                        "Last checked "
                        (format_timestamp(checked))
                        @if let Some(code) = monitor.last_status_code {
                            " (HTTP " (code) ")"
                        }
                    }
                }
            }
        }

        section class="card" {
            header {
                h2 class="text-base font-semibold tracking-[-0.015em]" { "Latency and check history" }
                p { "Recent check results for this monitor." }
            }
            section class="space-y-4" {
                div id="monitor-latency-chart" class="rounded-lg border border-border bg-background/60 p-3 overflow-x-auto" {
                    @if latency_points.is_empty() {
                        p class="text-xs text-muted-foreground text-center py-4" { "Latency bars appear after the first check." }
                    } @else {
                        div class="sparkline-grid" aria-label="Latency sparkline" {
                            @for pt in &latency_points {
                                @let pct = ((pt.latency_ms.max(0) * 100) / max_latency).clamp(12, 100);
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
                                @let tone_cls = match pt.status.as_str() {
                                    "up" => "uptime-bar-up",
                                    "degraded" => "uptime-bar-degraded",
                                    _ => "uptime-bar-down",
                                };
                                @let bar_cls = format!("sparkline-col {tone_cls} {height_cls}");
                                div
                                    class=(bar_cls)
                                    title=(format!("{} · {} ms ({})", pt.checked_at, pt.latency_ms, pt.status))
                                {}
                            }
                        }
                    }
                }
                (latency_script)

                p id="monitor-checks-empty" class=(if page.items.is_empty() { "text-sm text-muted-foreground py-4 text-center" } else { "text-sm text-muted-foreground py-4 text-center hidden" }) {
                    "No checks recorded yet. Click \"Run check now\" to run one now."
                }
                div id="monitor-checks-wrap" class="overflow-x-auto" {
                    table class="table w-full text-sm" {
                        thead {
                            tr {
                                th { "Checked at" }
                                th { "Status" }
                                th { "HTTP" }
                                th { "Latency" }
                                th { "Details" }
                            }
                        }
                        tbody id="monitor-checks-tbody" {
                            @for row in &page.items {
                                tr {
                                    td class="text-xs whitespace-nowrap" { (format_timestamp(&row.checked_at)) }
                                    td { (status_badge(&row.status)) }
                                    td class="font-mono" {
                                        @if let Some(code) = row.status_code {
                                            (code)
                                        } @else {
                                            "N/A"
                                        }
                                    }
                                    td class="font-mono whitespace-nowrap" { (row.latency_ms) " ms" }
                                    td class="text-xs text-muted-foreground" {
                                        (row.error_message.as_deref().unwrap_or("OK"))
                                    }
                                }
                            }
                        }
                    }
                }

                @if let Some(href) = next_href {
                    div class="flex justify-end" {
                        a href=(href) class="btn-outline btn-sm" { "Older checks" }
                    }
                }
            }
        }
    };

    Ok((
        jar,
        shell_themed(
            &ctx,
            &brand,
            Some(&session),
            theme,
            &monitor.name,
            flash.as_ref(),
            body,
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn authenticated_user_views_monitor_and_history_without_leaking_secret() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        let monitor_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        let secret_plain = "Bearer top-secret-should-never-render";
        let secret_enc = app
            .ctx
            .auth
            .encrypt_str("monitor_auth", secret_plain)
            .unwrap();

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             auth_header_enc, position, status, last_status_code, last_latency_ms, last_checked_at, \
             consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Checkout API', 'checkout-api', 'https://example.com/health', 'GET', 200, 60, \
             ?, 1.0, 'up', 200, 42, ?, 0, 1, 'usr_1', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&secret_enc)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let chk_id = id::new("chk");
        sqlx::query(
            "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, error_message, checked_at) \
             VALUES (?, ?, 'up', 200, 42, NULL, ?)",
        )
        .bind(&chk_id)
        .bind(&monitor_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let resp = app
            .get_with_cookie(&format!("/monitors/{monitor_id}"), &cookie)
            .await;
        resp.assert_ok()
            .assert_contains("Checkout API")
            .assert_contains("monitor-latency-data")
            .assert_contains("Encrypted at rest")
            .assert_contains(&format!("/webhooks/heartbeat/{monitor_id}"))
            .assert_contains(&format!("/monitors/{monitor_id}/toggle?from=show"))
            .assert_contains(
                "href=\"/go/checkout-api\" target=\"_blank\" rel=\"noopener noreferrer\"",
            )
            .assert_contains(">Pause</button>")
            .assert_contains("42 ms");
        assert!(!resp.text().contains(secret_plain));
        assert!(!resp.text().contains(&secret_enc));
    }

    #[tokio::test]
    async fn missing_monitor_returns_404_and_unauthenticated_returns_401() {
        let app = crate::test_app().await;
        app.get("/monitors/mon_missing").await.assert_unauthorized();

        let cookie = app.acting_as("usr_1", "member").await;
        app.get_with_cookie("/monitors/mon_missing", &cookie)
            .await
            .assert_not_found();
    }
}
