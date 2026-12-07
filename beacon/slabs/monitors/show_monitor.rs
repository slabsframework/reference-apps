use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::{
    build_monitor_href, check_result_row, load_latency_buckets, paused_badge, render_latency_chart,
    render_run_check_button, toggle_monitor_form, LatencyChartData, TimeWindow, TimeWindowBounds,
};
use crate::discovered_slabs::_layout::{
    format_timestamp, load_brand_for_org, resolve_theme, shell_themed, status_badge,
    take_one_time_heartbeat_secret, ShellNav,
};
use crate::discovered_slabs::_organizations::load_current_organization;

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

#[derive(Debug, Default, Deserialize)]
struct MonitorShowQuery {
    cursor: Option<String>,
    limit: Option<u32>,
    window: Option<String>,
    to: Option<String>,
}

fn render_check_row(row: &CheckResultRow) -> Markup {
    check_result_row(
        &row.checked_at,
        &row.status,
        row.status_code,
        row.latency_ms,
        row.error_message.as_deref().unwrap_or("OK"),
    )
}

fn render_older_checks_control(next_href: Option<&str>, oob: bool) -> Markup {
    match next_href {
        Some(href) => maud! {
            div
                id="monitor-checks-more"
                class="flex justify-end"
                hx-swap-oob=[oob.then_some("outerHTML")]
            {
                a
                    href=(href)
                    hx-get=(href)
                    hx-swap="none"
                    hx-sync="this:drop"
                    class="btn-outline btn-sm"
                { "Older checks" }
            }
        },
        None if oob => htmx::oob_delete("monitor-checks-more"),
        None => maud! {},
    }
}

fn render_history_card(
    monitor_id: &str,
    bounds: &TimeWindowBounds,
    chart: &LatencyChartData,
    latency_script: Markup,
    page: &CursorPage<CheckResultRow>,
    next_href: Option<&str>,
) -> Markup {
    let active_to = if bounds.is_live {
        None
    } else {
        Some(bounds.end.timestamp())
    };
    let latest_href = build_monitor_href(monitor_id, bounds.window, None, None, None);

    maud! {
        section id="monitor-history-card" class="card" {
            header {
                div class="flex flex-wrap items-start justify-between gap-3" {
                    div class="space-y-0.5 min-w-0" {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "Latency and check history" }
                        p class="flex flex-wrap items-center gap-2" {
                            span { (bounds.format_range_summary()) }
                            @if !bounds.is_live {
                                a
                                    href=(latest_href)
                                    hx-get=(latest_href)
                                    hx-target="#monitor-history-card"
                                    hx-swap="outerHTML"
                                    hx-push-url="true"
                                    class="text-xs font-medium text-foreground underline underline-offset-2 hover:opacity-80"
                                {
                                    "Jump to latest"
                                }
                            }
                        }
                    }
                    nav class="bc-filter-group shrink-0" aria-label="Time window" {
                        @for opt in TimeWindow::ALL {
                            @let href = build_monitor_href(monitor_id, opt, None, None, None);
                            @let active = opt == bounds.window;
                            a
                                href=(href)
                                hx-get=(href)
                                hx-target="#monitor-history-card"
                                hx-swap="outerHTML"
                                hx-push-url="true"
                                class=(if active { "bc-filter-tab bc-filter-tab-active" } else { "bc-filter-tab" })
                                aria-current=[active.then_some("page")]
                                aria-label=(format!("Show {}", opt.long_label()))
                                title=(format!("Show {}", opt.long_label()))
                            {
                                (opt.label())
                            }
                        }
                    }
                }
            }
            section class="space-y-4" data-window=(bounds.window.as_str()) data-to=[active_to] {
                (render_latency_chart(monitor_id, bounds, chart, false))
                (latency_script)

                p id="monitor-checks-empty" class=(if page.items.is_empty() { "text-sm text-muted-foreground py-4 text-center" } else { "text-sm text-muted-foreground py-4 text-center hidden" }) {
                    @if bounds.is_live {
                        "No checks recorded in the " (bounds.window.recent_phrase()) ". Click \"Run check now\" to run one now."
                    } @else {
                        "No checks recorded in this time window."
                    }
                }
                div id="monitor-checks-wrap" class="bc-check-log" {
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
                        tbody id="monitor-checks-tbody" hx-ext="ignore:morph" {
                            @for row in &page.items {
                                (render_check_row(row))
                            }
                        }
                    }
                }

                (render_older_checks_control(next_href, false))
            }
        }
    }
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(monitor_id): Path<String>,
    SlabQuery(query): SlabQuery<MonitorShowQuery>,
) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;

    // slabs:allow-unscoped: current organization membership resolved before the query
    let monitor: MonitorDetail = sqlx::query_as(
        "SELECT id, name, slug, url, method, expected_status, interval_secs, \
                (auth_header_enc IS NOT NULL) AS has_auth_header, \
                status, last_status_code, last_latency_ms, last_checked_at, \
                consecutive_failures, enabled \
         FROM monitors \
         WHERE id = ? AND organization_id = ?",
    )
    .bind(&monitor_id)
    .bind(&org.id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("monitor not found"))?;

    let pagination = Pagination {
        cursor: query.cursor.clone(),
        limit: query.limit,
    };
    let page_limit = pagination.clamped_limit(20, 100);
    let fetch_limit = pagination.fetch_limit(20, 100);
    let limit_usize = usize::try_from(page_limit).unwrap_or(20);
    let cursor = pagination
        .cursor
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let window = TimeWindow::from_query(query.window.as_deref());
    let to_param = query
        .to
        .as_deref()
        .and_then(|raw| raw.trim().parse::<i64>().ok());
    let bounds = TimeWindowBounds::resolve(ctx.clock.now(), window, to_param);
    let active_to = if bounds.is_live {
        None
    } else {
        Some(bounds.end.timestamp())
    };

    let rows: Vec<CheckResultRow> = sqlx::query_as(
        "SELECT id, status, status_code, latency_ms, error_message, checked_at \
         FROM check_results \
         WHERE monitor_id = ? \
           AND checked_at >= ? \
           AND (? IS NULL OR checked_at < ?) \
           AND (? IS NULL OR id < ?) \
         ORDER BY id DESC \
         LIMIT ?",
    )
    .bind(&monitor.id)
    .bind(&bounds.start_rfc3339)
    .bind(&bounds.end_exclusive_rfc3339)
    .bind(&bounds.end_exclusive_rfc3339)
    .bind(&cursor)
    .bind(&cursor)
    .bind(fetch_limit)
    .fetch_all(ctx.db.reader())
    .await?;

    let page = CursorPage::from_rows(rows, limit_usize, |r| r.id.clone());
    let next_href = page.next_cursor.as_ref().map(|cur| {
        build_monitor_href(
            &monitor.id,
            bounds.window,
            active_to,
            Some(cur),
            pagination.limit.map(|_| page_limit),
        )
    });

    let is_boosted = headers
        .get("hx-boosted")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));

    if htmx::is_htmx(&headers) && !is_boosted && cursor.is_some() {
        let fragment = maud! {
            @if !page.items.is_empty() {
                table {
                    tbody hx-swap-oob="beforeend:#monitor-checks-tbody" {
                        @for row in &page.items {
                            (render_check_row(row))
                        }
                    }
                }
            }
            (render_older_checks_control(next_href.as_deref(), true))
        };
        return Ok((jar, fragment));
    }

    let chart = load_latency_buckets(ctx.db.reader(), &monitor.id, &bounds).await?;
    let latency_points = chart.to_points();
    let latency_script = json_script("monitor-latency-data", &latency_points)?;
    let history_card = render_history_card(
        &monitor.id,
        &bounds,
        &chart,
        latency_script,
        &page,
        next_href.as_deref(),
    );

    if htmx::is_htmx(&headers) && !is_boosted {
        let fragment = maud! {
            (history_card)
            (render_run_check_button(&monitor.id, bounds.window, true))
        };
        return Ok((jar, fragment));
    }

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let (jar, one_time_hb_secret) = take_one_time_heartbeat_secret(&ctx, jar, &monitor.id);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand_for_org(&ctx, &org).await;
    let heartbeat_path = crate::routes::webhooks::receive_heartbeat(&monitor.id);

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
                (render_run_check_button(&monitor.id, bounds.window, false))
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

        (history_card)
    };

    Ok((
        jar,
        shell_themed(
            &ctx,
            &brand,
            &ShellNav::new(
                Some(&session),
                Some(&org),
                crate::routes::monitors::list_monitors(),
            ),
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
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };

    async fn seed_monitor_with_checks(
        app: &slabs::test::TestApp,
        slug: &str,
        check_count: usize,
    ) -> String {
        let monitor_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, last_status_code, last_latency_ms, last_checked_at, \
             consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'API Monitor', ?, 'https://example.com/health', 'GET', 200, 60, \
             1.0, 'up', 200, 15, ?, 0, 1, 'usr_1', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(slug)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        for i in 1..=check_count {
            let chk_id = format!("chk_{i:04}");
            let latency_ms = i64::try_from(i).unwrap();
            let detail = format!("check-{i:04}");
            sqlx::query(
                "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, error_message, checked_at) \
                 VALUES (?, ?, 'up', 200, ?, ?, ?)",
            )
            .bind(&chk_id)
            .bind(&monitor_id)
            .bind(latency_ms)
            .bind(&detail)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        monitor_id
    }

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
            .assert_contains("42 ms")
            .assert_contains("bc-check-log")
            .assert_contains("bc-check-when");
        assert!(!resp.text().contains("Older checks"));
        assert!(!resp.text().contains("monitor-checks-more"));
        assert!(!resp.text().contains(secret_plain));
        assert!(!resp.text().contains(&secret_enc));
    }

    #[tokio::test]
    async fn older_checks_button_is_not_rendered_when_all_checks_fit_on_first_page() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        let monitor_id = seed_monitor_with_checks(&app, "exact-20", 20).await;
        let resp = app
            .get_with_cookie(&format!("/monitors/{monitor_id}"), &cookie)
            .await;
        resp.assert_ok()
            .assert_contains("check-0020")
            .assert_contains("check-0001");
        assert!(!resp.text().contains("Older checks"));
        assert!(!resp.text().contains("monitor-checks-more"));
    }

    #[tokio::test]
    async fn htmx_older_checks_appends_rows_in_place_and_removes_button_when_exhausted() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        let monitor_id = seed_monitor_with_checks(&app, "paged-45", 45).await;

        // Initial page renders newest 20 rows (0045..=0026) and HTMX "Older checks" button.
        let page1 = app
            .get_with_cookie(&format!("/monitors/{monitor_id}"), &cookie)
            .await;
        page1
            .assert_ok()
            .assert_contains("check-0045")
            .assert_contains("check-0026")
            .assert_contains("id=\"monitor-checks-tbody\" hx-ext=\"ignore:morph\"")
            .assert_contains("id=\"monitor-checks-more\"")
            .assert_contains(&format!(
                "hx-get=\"/monitors/{monitor_id}?cursor=chk_0026\""
            ))
            .assert_contains("hx-swap=\"none\"")
            .assert_contains(">Older checks</a>");
        assert!(!page1.text().contains("hx-ext=\"morph\""));
        assert!(!page1.text().contains("idiomorph-ext"));
        assert!(!page1.text().contains("check-0025"));

        // First HTMX click appends rows 0025..=0006 and updates the button cursor to chk_0006.
        let req2 = Request::builder()
            .method(Method::GET)
            .uri(format!("/monitors/{monitor_id}?cursor=chk_0026"))
            .header(header::COOKIE, &cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let page2 = app.request(req2).await;
        page2
            .assert_ok()
            .assert_contains("hx-swap-oob=\"beforeend:#monitor-checks-tbody\"")
            .assert_contains("check-0025")
            .assert_contains("check-0006")
            .assert_contains("id=\"monitor-checks-more\"")
            .assert_contains("hx-swap-oob=\"outerHTML\"")
            .assert_contains(&format!(
                "hx-get=\"/monitors/{monitor_id}?cursor=chk_0006\""
            ))
            .assert_contains(">Older checks</a>");
        assert!(!page2.text().contains("<!DOCTYPE html>"));
        assert!(!page2.text().contains("check-0005"));

        // Final HTMX click appends rows 0005..=0001 and deletes the button because no more rows exist.
        let req3 = Request::builder()
            .method(Method::GET)
            .uri(format!("/monitors/{monitor_id}?cursor=chk_0006"))
            .header(header::COOKIE, &cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let page3 = app.request(req3).await;
        page3
            .assert_ok()
            .assert_contains("hx-swap-oob=\"beforeend:#monitor-checks-tbody\"")
            .assert_contains("check-0005")
            .assert_contains("check-0001")
            .assert_contains("id=\"monitor-checks-more\"")
            .assert_contains("hx-swap-oob=\"delete\"");
        assert!(!page3.text().contains("Older checks"));
        assert!(!page3.text().contains("<!DOCTYPE html>"));

        // Stale cursor with 0 rows still cleanly deletes the button without emitting an empty table.
        let req_empty = Request::builder()
            .method(Method::GET)
            .uri(format!("/monitors/{monitor_id}?cursor=chk_0001"))
            .header(header::COOKIE, &cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let empty_page = app.request(req_empty).await;
        empty_page
            .assert_ok()
            .assert_contains("id=\"monitor-checks-more\"")
            .assert_contains("hx-swap-oob=\"delete\"");
        assert!(!empty_page.text().contains("<tbody"));
        assert!(!empty_page.text().contains("Older checks"));

        // Non-HTMX navigation with ?cursor=... still renders a full HTML document (progressive enhancement).
        let plain_page2 = app
            .get_with_cookie(&format!("/monitors/{monitor_id}?cursor=chk_0026"), &cookie)
            .await;
        plain_page2
            .assert_ok()
            .assert_contains("<!DOCTYPE html>")
            .assert_contains("check-0025")
            .assert_contains("check-0006")
            .assert_contains(">Older checks</a>");
    }

    #[tokio::test]
    async fn htmx_older_checks_removes_button_immediately_on_exact_page_boundary() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        let monitor_id = seed_monitor_with_checks(&app, "exact-40", 40).await;

        let req2 = Request::builder()
            .method(Method::GET)
            .uri(format!("/monitors/{monitor_id}?cursor=chk_0021"))
            .header(header::COOKIE, &cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let page2 = app.request(req2).await;
        page2
            .assert_ok()
            .assert_contains("hx-swap-oob=\"beforeend:#monitor-checks-tbody\"")
            .assert_contains("check-0020")
            .assert_contains("check-0001")
            .assert_contains("id=\"monitor-checks-more\"")
            .assert_contains("hx-swap-oob=\"delete\"");
        assert!(!page2.text().contains("Older checks"));
    }

    #[tokio::test]
    async fn time_window_filters_and_x_axis_labels_scope_events_and_chart() {
        use chrono::{Duration, SecondsFormat};

        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        let monitor_id = id::new("mon");
        let now = app.ctx.clock.now();
        let now_rfc = now.to_rfc3339_opts(SecondsFormat::Micros, true);
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, last_status_code, last_latency_ms, last_checked_at, \
             consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Window API', 'window-api', 'https://example.com/health', 'GET', 200, 60, \
             1.0, 'up', 200, 20, ?, 0, 1, 'usr_1', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&now_rfc)
        .bind(&now_rfc)
        .bind(&now_rfc)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let samples = [
            ("chk_01_within_1h", Duration::minutes(20), 12_i64, "evt-1h"),
            ("chk_02_within_4h", Duration::hours(2), 24_i64, "evt-4h"),
            ("chk_03_within_12h", Duration::hours(8), 36_i64, "evt-12h"),
            ("chk_04_within_24h", Duration::hours(18), 48_i64, "evt-24h"),
            ("chk_05_within_1w", Duration::days(4), 60_i64, "evt-1w"),
            (
                "chk_06_older_than_1w",
                Duration::days(10),
                72_i64,
                "evt-10d",
            ),
        ];

        for (chk_id, ago, latency_ms, detail) in samples {
            let checked_at = (now - ago).to_rfc3339_opts(SecondsFormat::Micros, true);
            sqlx::query(
                "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, error_message, checked_at) \
                 VALUES (?, ?, 'up', 200, ?, ?, ?)",
            )
            .bind(chk_id)
            .bind(&monitor_id)
            .bind(latency_ms)
            .bind(detail)
            .bind(&checked_at)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        // Default (1h): renders all 5 filter tabs, 5 X-axis ticks, and only the 1h event.
        let r_1h = app
            .get_with_cookie(&format!("/monitors/{monitor_id}"), &cookie)
            .await;
        r_1h.assert_ok()
            .assert_contains("aria-label=\"Time window\"")
            .assert_contains(">1h</a>")
            .assert_contains(">4h</a>")
            .assert_contains(">12h</a>")
            .assert_contains(">24h</a>")
            .assert_contains(">1w</a>")
            .assert_contains("class=\"sparkline-axis\"")
            .assert_contains("aria-label=\"Latency timeline\"")
            .assert_contains("evt-1h");
        let h_1h = r_1h.text();
        assert_eq!(h_1h.matches("class=\"sparkline-axis-tick").count(), 5);
        assert!(!h_1h.contains("evt-4h"));
        assert!(!h_1h.contains("evt-12h"));
        assert!(!h_1h.contains("evt-24h"));
        assert!(!h_1h.contains("evt-1w"));
        assert!(!h_1h.contains("evt-10d"));

        // 4h window includes 1h + 4h events only.
        let r_4h = app
            .get_with_cookie(&format!("/monitors/{monitor_id}?window=4h"), &cookie)
            .await;
        r_4h.assert_ok()
            .assert_contains("evt-1h")
            .assert_contains("evt-4h")
            .assert_contains("Check results from the last 4 hours.");
        assert!(!r_4h.text().contains("evt-12h"));

        // 12h window includes 1h + 4h + 12h events only.
        let r_12h = app
            .get_with_cookie(&format!("/monitors/{monitor_id}?window=12h"), &cookie)
            .await;
        r_12h
            .assert_ok()
            .assert_contains("evt-1h")
            .assert_contains("evt-4h")
            .assert_contains("evt-12h");
        assert!(!r_12h.text().contains("evt-24h"));

        // 24h window includes up to 24h events only.
        let r_24h = app
            .get_with_cookie(&format!("/monitors/{monitor_id}?window=24h"), &cookie)
            .await;
        r_24h
            .assert_ok()
            .assert_contains("evt-1h")
            .assert_contains("evt-24h")
            .assert_contains("UTC</time>");
        assert!(!r_24h.text().contains("evt-1w"));

        // 1w window includes up to 1w events, excludes 10-day-old event.
        let r_1w = app
            .get_with_cookie(&format!("/monitors/{monitor_id}?window=1w"), &cookie)
            .await;
        r_1w.assert_ok()
            .assert_contains("evt-1h")
            .assert_contains("evt-1w")
            .assert_contains("Check results from the last week.");
        assert!(!r_1w.text().contains("evt-10d"));
    }

    #[tokio::test]
    async fn timeline_arrows_navigate_backward_and_forward_across_windows() {
        use chrono::{Duration, SecondsFormat};

        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        let monitor_id = id::new("mon");
        let now = app.ctx.clock.now();
        let now_secs = now.timestamp();
        let now_rfc = now.to_rfc3339_opts(SecondsFormat::Micros, true);

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, last_status_code, last_latency_ms, last_checked_at, \
             consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Pan API', 'pan-api', 'https://example.com/health', 'GET', 200, 60, \
             1.0, 'up', 200, 15, ?, 0, 1, 'usr_1', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&now_rfc)
        .bind(&now_rfc)
        .bind(&now_rfc)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let entries = [
            ("chk_live", Duration::minutes(15), "in-live-window"),
            ("chk_prev1", Duration::minutes(90), "in-prev1-window"),
            ("chk_prev2", Duration::minutes(150), "in-prev2-window"),
        ];
        for (chk_id, ago, detail) in entries {
            let ts = (now - ago).to_rfc3339_opts(SecondsFormat::Micros, true);
            sqlx::query(
                "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, error_message, checked_at) \
                 VALUES (?, ?, 'up', 200, 18, ?, ?)",
            )
            .bind(chk_id)
            .bind(&monitor_id)
            .bind(detail)
            .bind(&ts)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        // Live 1h window: back arrow links to `now - 3600`, forward arrow is disabled.
        let prev1_to = now_secs - 3_600;
        let live_resp = app
            .get_with_cookie(&format!("/monitors/{monitor_id}"), &cookie)
            .await;
        live_resp
            .assert_ok()
            .assert_contains("in-live-window")
            .assert_contains(&format!("href=\"/monitors/{monitor_id}?to={prev1_to}\""))
            .assert_contains("aria-label=\"Previous 1 hour\"")
            .assert_contains("disabled")
            .assert_contains("aria-label=\"Next 1 hour\"");
        assert!(!live_resp.text().contains("in-prev1-window"));
        assert!(!live_resp.text().contains("Jump to latest"));

        // Step back 1 hour: shows prev1 event, hides live & prev2, forward arrow returns to live URL.
        let prev2_to = prev1_to - 3_600;
        let prev1_req = Request::builder()
            .method(Method::GET)
            .uri(format!("/monitors/{monitor_id}?to={prev1_to}"))
            .header(header::COOKIE, &cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let prev1_resp = app.request(prev1_req).await;
        prev1_resp
            .assert_ok()
            .assert_contains("id=\"monitor-history-card\"")
            .assert_contains("in-prev1-window")
            .assert_contains("Jump to latest")
            .assert_contains(&format!("href=\"/monitors/{monitor_id}?to={prev2_to}\""))
            .assert_contains(&format!(
                "href=\"/monitors/{monitor_id}\" hx-get=\"/monitors/{monitor_id}\" hx-target=\"#monitor-history-card\" hx-swap=\"outerHTML\" hx-push-url=\"true\" class=\"sparkline-nav-btn\" aria-label=\"Next 1 hour\""
            ));
        assert!(!prev1_resp.text().contains("<!DOCTYPE html>"));
        assert!(!prev1_resp.text().contains("in-live-window"));
        assert!(!prev1_resp.text().contains("in-prev2-window"));

        // Step back 2 hours: shows prev2 event, forward arrow steps to prev1_to (not live).
        let prev2_resp = app
            .get_with_cookie(&format!("/monitors/{monitor_id}?to={prev2_to}"), &cookie)
            .await;
        prev2_resp
            .assert_ok()
            .assert_contains("in-prev2-window")
            .assert_contains(&format!(
                "href=\"/monitors/{monitor_id}?to={prev1_to}\" hx-get=\"/monitors/{monitor_id}?to={prev1_to}\" hx-target=\"#monitor-history-card\" hx-swap=\"outerHTML\" hx-push-url=\"true\" class=\"sparkline-nav-btn\" aria-label=\"Next 1 hour\""
            ));
        assert!(!prev2_resp.text().contains("in-prev1-window"));
        assert!(!prev2_resp.text().contains("in-live-window"));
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

    #[tokio::test]
    async fn monitor_in_another_organization_is_not_found() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let monitor_id = id::new("mon");
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Hidden', 'hidden-monitor', 'https://example.com', 'GET', 200, 60, \
                     1.0, 'up', 0, 1, 'usr_1', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let user_id = id::new("usr");
        let org_id = id::new("org");
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at) \
             VALUES (?, 'other@example.com', 'Other', 'hash', 'member', ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'Other Org', ?, ?)",
        )
        .bind(&org_id)
        .bind(format!(
            "other-{}",
            &org_id[org_id.len().saturating_sub(6)..]
        ))
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, ?, 'member', ?)",
        )
        .bind(&org_id)
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let cookie = app.acting_as(&user_id, "admin").await;
        app.get_with_cookie(&format!("/monitors/{monitor_id}"), &cookie)
            .await
            .assert_not_found();
    }
}
