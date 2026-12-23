use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::{
    build_monitor_href, fold_check_rows, format_expected_status, load_latency_buckets,
    load_status_summary, monitor_name_form, monitor_name_heading, paused_badge,
    render_check_log_item, render_latency_chart, render_run_check_button, render_status_summary,
    toggle_monitor_form, CheckLogEntry, CheckLogItem, TimeWindow, TimeWindowBounds,
};
use super::_probes::ProbeType;
use crate::discovered_slabs::_layout::{
    format_timestamp, load_brand, load_viewer, shell, status_badge, ShellNav,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/monitors/{monitor_id}", handle)
        .name("monitors.show")
        .summary("Inspect monitor latency history, recent checks, and heartbeat ping URL")
}

#[derive(Debug, Default, Deserialize)]
struct ShowMonitorQuery {
    window: Option<String>,
    to: Option<i64>,
    rename: Option<u8>,
    checks: Option<String>,
}

/// Check log rows shown before "Show older checks". Healthy runs count as one row.
const RECENT_CHECK_ITEMS: usize = 20;

#[derive(Debug, sqlx::FromRow)]
struct MonitorDetail {
    id: String,
    name: String,
    slug: String,
    url: String,
    probe_type: String,
    method: String,
    expected_status: i64,
    interval_secs: i64,
    status: String,
    last_status_code: Option<i64>,
    last_latency_ms: Option<i64>,
    last_checked_at: Option<String>,
    enabled: i64,
    ping_token_enc: Option<String>,
    created_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(monitor_id): Path<String>,
    SlabQuery(query): SlabQuery<ShowMonitorQuery>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let brand = load_brand(&ctx).await;
    let viewer = load_viewer(&ctx, Some(&session)).await;

    // slabs:allow-unscoped: single-tenant flat team where all teammates view monitors
    let monitor: MonitorDetail = sqlx::query_as(
        "SELECT id, name, slug, url, probe_type, method, expected_status, interval_secs, status, \
                last_status_code, last_latency_ms, last_checked_at, enabled, ping_token_enc, created_at \
         FROM monitors \
         WHERE id = ?",
    )
    .bind(&monitor_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("Monitor not found."))?;

    let window = TimeWindow::from_query(query.window.as_deref());
    let bounds = TimeWindowBounds::resolve(ctx.clock.now(), window, query.to);
    let chart = load_latency_buckets(ctx.db.reader(), &monitor.id, &bounds).await?;

    let checks: Vec<CheckLogEntry> = sqlx::query_as(
        "SELECT status, status_code, latency_ms, error_message, response_snippet, checked_at \
         FROM check_results \
         WHERE monitor_id = ? \
         ORDER BY id DESC \
         LIMIT 300",
    )
    .bind(&monitor.id)
    .fetch_all(ctx.db.reader())
    .await?;
    let all_check_items = fold_check_rows(&checks);
    let show_all_checks = query.checks.as_deref() == Some("all");
    let hidden_check_items = if show_all_checks {
        0
    } else {
        all_check_items.len().saturating_sub(RECENT_CHECK_ITEMS)
    };
    let check_items = all_check_items
        .get(..all_check_items.len() - hidden_check_items)
        .unwrap_or(&all_check_items);
    let has_folded_runs = check_items
        .iter()
        .any(|item| matches!(item, CheckLogItem::HealthyRun { .. }));

    let ping_url = monitor
        .ping_token_enc
        .as_deref()
        .and_then(|enc| ctx.auth.decrypt_str("monitor_ping", enc).ok())
        .map(|token| ctx.public_url(Some(&headers), &crate::routes::monitors::ping(&token)));

    let history_card = maud! {
        article id="monitor-history-card" class="card min-w-0" {
            header {
                div class="flex flex-wrap items-center justify-between gap-3" {
                    div class="space-y-0.5" {
                        h2 { "Response times" }
                        p { (bounds.format_range_summary()) }
                    }
                    nav aria-label="Time window" class="bc-filter-group" {
                        @for w in TimeWindow::ALL {
                            @let href = build_monitor_href(&monitor.id, w, None, None, None);
                            a
                                href=(href)
                                hx-get=(href)
                                hx-target="#monitor-history-card"
                                hx-swap="outerHTML"
                                hx-push-url="true"
                                class=(if w == window { "bc-filter-tab bc-filter-tab-active" } else { "bc-filter-tab" })
                            {
                                (w.label())
                            }
                        }
                    }
                }
            }
            section class="space-y-4" {
                (render_latency_chart(&monitor.id, &bounds, &chart, false))
            }
        }
    };

    // The time window tabs and chart arrows swap only the history card. Other HTMX requests,
    // such as rename and cancel, take the full page and select the fragment they need.
    let targets_history = headers
        .get("hx-target")
        .is_some_and(|target| target == "monitor-history-card");
    if htmx::is_htmx(&headers) && targets_history {
        return Ok((jar, history_card).into_response());
    }

    let probe_kind = ProbeType::parse(&monitor.probe_type);
    let status_summary = load_status_summary(
        ctx.db.reader(),
        &monitor.id,
        &monitor.status,
        monitor.enabled != 0,
        &monitor.created_at,
        ctx.clock.now(),
    )
    .await?;
    let delete_url = crate::routes::monitors::delete_monitor(&monitor.id);
    let delete_headers =
        htmx::action_token_headers(&ctx.auth, &session.id, &Method::DELETE, &delete_url);

    let body = maud! {
        div class="space-y-7" {
            nav aria-label="Breadcrumb" {
                ol class="bc-breadcrumb" {
                    li { a href=(crate::routes::monitors::list_monitors()) class="hover:text-foreground transition-colors" { "Monitors" } }
                    li aria-hidden="true" { "/" }
                    li aria-current="page" class="text-foreground font-medium" { (monitor.name) }
                }
            }

            header class="flex flex-wrap items-start justify-between gap-4" {
                div class="space-y-1.5 min-w-0" {
                    div class="flex flex-wrap items-center gap-2.5" {
                        @if query.rename.is_some() {
                            (monitor_name_form(&monitor.id, &monitor.name, None))
                        } @else {
                            (monitor_name_heading(&monitor.id, &monitor.name))
                        }
                        span id="monitor-current-status" { (status_badge(&monitor.status)) }
                        @if probe_kind != ProbeType::Http {
                            span class="badge-outline font-mono" { (probe_kind.badge_label()) }
                        }
                        (paused_badge(&monitor.id, monitor.enabled, false))
                    }
                    (render_status_summary(&status_summary, false))
                    p class="text-sm font-mono text-muted-foreground break-all" {
                        @if probe_kind == ProbeType::Smtp {
                            "SMTP " (monitor.url) " · EHLO every " (monitor.interval_secs) "s"
                        } @else if probe_kind == ProbeType::Mcp {
                            "MCP " (monitor.url) " · OAuth discovery every " (monitor.interval_secs) "s"
                        } @else {
                            (monitor.method) " " (monitor.url) " · expects " (format_expected_status(monitor.expected_status)) " every " (monitor.interval_secs) "s"
                        }
                    }
                    @if let Some(ref checked_at) = monitor.last_checked_at {
                        p class="text-xs text-muted-foreground" {
                            "Last checked " (format_timestamp(checked_at))
                            @if let Some(code) = monitor.last_status_code { " · " (probe_kind.code_prefix()) " " (code) }
                            @if let Some(ms) = monitor.last_latency_ms { " · " (ms) " ms" }
                        }
                    }
                }
                div class="flex flex-wrap items-center gap-2 shrink-0 max-w-full" {
                    a href=(crate::routes::status::show_service(&monitor.slug)) class="btn-outline btn-sm" {
                        "History"
                    }
                    (render_run_check_button(&monitor.id, window, false))
                    (toggle_monitor_form(&monitor.id, monitor.enabled, Some("show")))
                }
            }

            div id="latest-check-result" role="status" aria-live="polite" class="empty:hidden" {}

            (history_card)

            @if let Some(ref url) = ping_url {
                article class="card min-w-0" {
                    header class="flex flex-wrap items-start justify-between gap-3" {
                        div class="space-y-1 min-w-0" {
                            h2 { "Cron and background job ping" }
                            p { "Call this private URL at the end of a scheduled job to mark this monitor up." }
                        }
                        button
                            type="button"
                            class="btn-outline btn-sm shrink-0"
                            data-copy-target="ping-curl-cmd"
                            data-copied-label="Copied"
                        { "Copy command" }
                    }
                    section {
                        pre class="rounded-md bg-background border border-border p-3 text-xs font-mono overflow-x-auto" {
                            code id="ping-curl-cmd" { "curl -fsS -X POST " (url) }
                        }
                    }
                }
            }

            article id="recent-checks" class="card min-w-0" {
                header {
                    h2 { "Recent checks" }
                    @if has_folded_runs {
                        p { "Beacon groups repeated healthy checks. Select a group to view each check." }
                    }
                }
                section {
                    @if checks.is_empty() {
                        p class="text-sm text-muted-foreground" { "No checks recorded yet." }
                    } @else {
                        div class="bc-check-log" {
                            table class="table w-full text-sm" {
                                thead {
                                    tr {
                                        th { "When" }
                                        th { "Status" }
                                        th { "HTTP" }
                                        th { "Latency" }
                                        th { "Details" }
                                    }
                                }
                                tbody id="monitor-checks-tbody" {
                                    @for item in check_items {
                                        (render_check_log_item(item))
                                    }
                                }
                            }
                        }
                        @if hidden_check_items > 0 {
                            a
                                href=(format!("{}?checks=all#recent-checks", crate::routes::monitors::show_monitor(&monitor.id)))
                                class="btn-outline btn-sm mt-3"
                            {
                                "Show older checks"
                            }
                        }
                    }
                }
            }

            article class="card min-w-0" {
                header class="flex flex-wrap items-start justify-between gap-3" {
                    div class="space-y-1 min-w-0" {
                        h2 { "Delete this monitor" }
                        p { "Removes the monitor from the status page and deletes all of its check history." }
                    }
                    button
                        type="button"
                        class="btn-outline btn-sm text-destructive shrink-0"
                        hx-delete=(delete_url)
                        hx-headers=(delete_headers)
                        hx-confirm=(format!("Delete {} and all its check history?", monitor.name))
                        hx-swap="none"
                    {
                        "Delete"
                    }
                }
            }
        }
    };

    let page = shell(
        &ctx,
        &brand,
        &ShellNav::new(
            Some(&session),
            &crate::routes::monitors::show_monitor(&monitor.id),
        )
        .viewer(viewer.as_ref())
        .section("Monitors"),
        &monitor.name,
        flash.as_ref(),
        body,
    );
    Ok((jar, page).into_response())
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;

    #[tokio::test]
    async fn shows_monitor_history_and_simple_ping_url() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let mon_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        let token = "SIMPLEPINGTOKEN123456789";
        let enc = app.ctx.auth.encrypt_str("monitor_ping", token).unwrap();

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             ping_token_enc, position, status, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Core API', 'core-api', 'https://api.example.com', 'GET', 0, 60, ?, 10.0, 'up', 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&enc)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.get_with_cookie(&format!("/monitors/{mon_id}"), &cookie)
            .await
            .assert_ok()
            .assert_contains("Core API")
            .assert_contains(&format!(
                "curl -fsS -X POST http://127.0.0.1:3000/ping/{token}"
            ));

        app.get_with_cookie(&format!("/monitors/{mon_id}?rename=1"), &cookie)
            .await
            .assert_ok()
            .assert_contains(&format!("action=\"/monitors/{mon_id}/name\""))
            .assert_contains("value=\"Core API\"");
    }

    #[tokio::test]
    async fn folds_consecutive_healthy_checks_and_keeps_failures_expanded() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let mon_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Core API', 'core-api', 'https://api.example.com', 'GET', 0, 60, 10.0, 'up', 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let seed = [
            ("chk_01", "up", Some(200), 11, None, "2026-12-16T14:57:00Z"),
            ("chk_02", "up", Some(200), 19, None, "2026-12-16T14:58:00Z"),
            (
                "chk_03",
                "down",
                Some(502),
                410,
                Some("Bad Gateway"),
                "2026-12-16T14:59:00Z",
            ),
            ("chk_04", "up", Some(200), 16, None, "2026-12-16T15:00:00Z"),
            ("chk_05", "up", Some(200), 9, None, "2026-12-16T15:01:00Z"),
            ("chk_06", "up", Some(200), 27, None, "2026-12-16T15:02:00Z"),
            ("chk_07", "up", Some(200), 13, None, "2026-12-16T15:03:00Z"),
        ];
        for (chk_id, status, code, latency, err, ts) in seed {
            sqlx::query(
                "INSERT INTO check_results \
                 (id, monitor_id, status, status_code, latency_ms, error_message, checked_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(chk_id)
            .bind(&mon_id)
            .bind(status)
            .bind(code)
            .bind(latency)
            .bind(err)
            .bind(ts)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        app.get_with_cookie(&format!("/monitors/{mon_id}"), &cookie)
            .await
            .assert_ok()
            .assert_contains("Beacon groups repeated healthy checks.")
            .assert_contains("2 healthy checks")
            .assert_contains("9 to 27 ms")
            .assert_contains("Recovered")
            .assert_contains("Bad Gateway")
            .assert_contains("11 to 19 ms");
    }

    #[tokio::test]
    async fn leads_with_how_long_the_monitor_has_been_down_and_offers_delete() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let mon_id = id::new("mon");
        let now_dt = app.ctx.clock.now();
        let now = slabs::prelude::format_rfc3339(now_dt);

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Core API', 'core-api', 'https://api.example.com', 'GET', 0, 60, 10.0, 'down', 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // One passing check, then 25 failures starting 25 minutes ago.
        let at = |mins_ago: i64| {
            slabs::prelude::format_rfc3339(now_dt - time::Duration::minutes(mins_ago))
        };
        let mut seed = vec![("chk_000".to_string(), "up", at(26))];
        for i in 0..25_i64 {
            seed.push((format!("chk_{:03}", i + 1), "down", at(25 - i)));
        }
        for (chk_id, status, ts) in &seed {
            sqlx::query(
                "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, error_message, checked_at) \
                 VALUES (?, ?, ?, 502, 40, 'Bad Gateway', ?)",
            )
            .bind(chk_id)
            .bind(&mon_id)
            .bind(status)
            .bind(ts)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        let html = app
            .get_with_cookie(&format!("/monitors/{mon_id}"), &cookie)
            .await
            .assert_ok()
            .assert_contains("id=\"monitor-status-summary\"")
            .assert_contains("Down since")
            .assert_contains(", 25 minutes ago")
            .assert_contains("Show older checks")
            .assert_contains("Delete this monitor")
            .assert_contains(&format!("hx-delete=\"/monitors/{mon_id}\""))
            .assert_contains(">History<")
            .text();
        assert!(!html.contains("Public history"));

        let all = app
            .get_with_cookie(&format!("/monitors/{mon_id}?checks=all"), &cookie)
            .await
            .assert_ok()
            .text();
        assert!(!all.contains("Show older checks"));
    }

    #[tokio::test]
    async fn says_how_long_a_healthy_monitor_has_been_up() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let mon_id = id::new("mon");
        let now_dt = app.ctx.clock.now();
        let created = slabs::prelude::format_rfc3339(now_dt - time::Duration::days(14));

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Core API', 'core-api', 'https://api.example.com', 'GET', 0, 60, 10.0, 'up', 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&created)
        .bind(&created)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.get_with_cookie(&format!("/monitors/{mon_id}"), &cookie)
            .await
            .assert_ok()
            .assert_contains("Up for 14 days");
    }
}
