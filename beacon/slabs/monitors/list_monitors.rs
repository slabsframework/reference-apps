use axum::extract::State;
use axum::http::HeaderMap;
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use super::_helpers::{paused_badge, toggle_monitor_form};
use crate::discovered_slabs::_action_tokens::delete_token_headers;
use crate::discovered_slabs::_layout::{
    icon_grip_vertical, icon_minus, icon_plus, load_brand_for_org, resolve_theme, shell_themed,
    status_badge, Brand, ShellNav,
};
use crate::discovered_slabs::_organizations::{
    load_principal_organization, CurrentOrganization, MAX_MONITORS,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/monitors", handle)
        .name("monitors.list")
        .summary("List configured HTTP monitors with cursor pagination")
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    enabled: Option<i64>,
    cursor: Option<String>,
    limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
struct MonitorRow {
    id: String,
    name: String,
    slug: String,
    url: String,
    method: String,
    expected_status: i64,
    interval_secs: i64,
    position: f64,
    status: String,
    last_status_code: Option<i64>,
    last_latency_ms: Option<i64>,
    last_checked_at: Option<String>,
    consecutive_failures: i64,
    enabled: i64,
    created_by: String,
    created_at: String,
    updated_at: String,
}

fn parse_cursor(raw: &str) -> SlabResult<(f64, String)> {
    let Some((pos_str, id_str)) = raw.split_once(':') else {
        return Err(SlabError::bad_request("invalid pagination cursor"));
    };
    let pos: f64 = pos_str
        .parse()
        .map_err(|_| SlabError::bad_request("invalid pagination cursor"))?;
    if !pos.is_finite() || id_str.trim().is_empty() {
        return Err(SlabError::bad_request("invalid pagination cursor"));
    }
    Ok((pos, id_str.to_string()))
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    SlabQuery(query): SlabQuery<ListQuery>,
) -> SlabResult<(CookieJar, HtmlOrJson<CursorPage<MonitorRow>>)> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;
    let org = load_principal_organization(&ctx, &jar, &headers, &principal).await?;

    let pagination = Pagination {
        cursor: query.cursor.clone(),
        limit: query.limit,
    };
    let page_limit = pagination.clamped_limit(25, 100);
    let fetch_limit = pagination.fetch_limit(25, 100);
    let limit_usize = usize::try_from(page_limit).unwrap_or(25);
    let cursor_parts = match pagination.cursor.as_deref().filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_cursor(raw)?),
        None => None,
    };

    let mut qb: QueryBuilder<sqlx::Sqlite> = QueryBuilder::new(
        "SELECT id, name, slug, url, method, expected_status, interval_secs, \
                position, status, last_status_code, last_latency_ms, last_checked_at, \
                consecutive_failures, enabled, created_by, created_at, updated_at \
         FROM monitors WHERE organization_id = ",
    );
    qb.push_bind(org.id.clone());

    if let Some(enabled) = query.enabled {
        qb.push(" AND enabled = ");
        qb.push_bind(enabled);
    }
    if let Some((cursor_pos, cursor_id)) = cursor_parts {
        qb.push(" AND ");
        qb.push("(position > ");
        qb.push_bind(cursor_pos);
        qb.push(" OR (position = ");
        qb.push_bind(cursor_pos);
        qb.push(" AND id > ");
        qb.push_bind(cursor_id);
        qb.push("))");
    }
    qb.push(" ORDER BY position ASC, id ASC LIMIT ");
    qb.push_bind(fetch_limit);

    let rows: Vec<MonitorRow> = qb
        .build_query_as::<MonitorRow>()
        .fetch_all(ctx.db.reader())
        .await?;

    let page = CursorPage::from_rows(rows, limit_usize, |m| format!("{}:{}", m.position, m.id));

    if principal.auth_kind == "bearer" {
        return Ok((jar, HtmlOrJson::Json(page)));
    }

    let session = ctx.auth.optional_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand_for_org(&ctx, &org).await;
    let (monitor_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE organization_id = ?")
            .bind(&org.id)
            .fetch_one(ctx.db.reader())
            .await?;

    let response = HtmlOrJson::negotiate(
        &headers,
        || {
            render_page(
                &ctx,
                &brand,
                session.as_ref(),
                theme,
                flash.as_ref(),
                &MonitorList {
                    query: &query,
                    page: &page,
                    org: &org,
                    monitor_count,
                },
            )
        },
        || page.clone(),
    );
    Ok((jar, response))
}

struct MonitorList<'a> {
    query: &'a ListQuery,
    page: &'a CursorPage<MonitorRow>,
    org: &'a CurrentOrganization,
    monitor_count: i64,
}

fn render_page(
    ctx: &AppCtx,
    brand: &Brand,
    session: Option<&Session>,
    theme: Theme,
    flash: Option<&Flash>,
    list: &MonitorList<'_>,
) -> Markup {
    let MonitorList {
        query,
        page,
        org,
        monitor_count,
    } = list;
    let can_add = org.role == "admin" && *monitor_count < MAX_MONITORS;
    let next_href = page.next_cursor.as_ref().map(|cur| match query.enabled {
        Some(en) => format!(
            "{}?enabled={en}&cursor={cur}",
            crate::routes::monitors::list_monitors()
        ),
        None => format!("{}?cursor={cur}", crate::routes::monitors::list_monitors()),
    });

    let body = maud! {
        div class="space-y-4" {
            div {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Monitors" }
                p class="text-sm text-muted-foreground mt-1" {
                    (org.name) " · " (monitor_count) " of " (MAX_MONITORS) " monitors."
                }
            }

        @if can_add {
        details class="card bc-disclosure" open[page.items.is_empty() && query.enabled.is_none()] {
            summary class="cursor-pointer flex items-center gap-3.5" {
                span class="bc-disclosure-icon" aria-hidden="true" {
                    (icon_plus("h-4 w-4 bc-disclosure-open"))
                    (icon_minus("h-4 w-4 bc-disclosure-close"))
                }
                div class="space-y-0.5 min-w-0" {
                    p class="text-base font-semibold leading-snug tracking-[-0.015em] text-foreground" { "Add monitor" }
                    p class="text-xs font-normal text-muted-foreground" { "Add an HTTP endpoint to check on a schedule." }
                }
            }
            section class="space-y-4" {
                div id="monitor-form-errors" role="status" aria-live="polite" {}
                form method="post"
                    action=(crate::routes::monitors::create_monitor())
                    hx-post=(crate::routes::monitors::create_monitor())
                    hx-target="#monitor-form-errors"
                    hx-swap="innerHTML"
                    class="grid grid-cols-1 sm:grid-cols-2 gap-4"
                {
                    div class="space-y-1.5" {
                        label for="name" class="label" { "Name" }
                        input id="name" name="name" type="text" autocomplete="off" required placeholder="Primary API" class="input w-full";
                    }
                    div class="space-y-1.5" {
                        label for="url" class="label" { "URL" }
                        input id="url" name="url" type="url" autocomplete="off" spellcheck="false" required placeholder="https://api.example.com/health" class="input w-full";
                    }
                    div class="space-y-1.5" {
                        label for="method" class="label" { "Method" }
                        select id="method" name="method" class="select w-full" {
                            option value="GET" selected { "GET" }
                            option value="HEAD" { "HEAD" }
                        }
                    }
                    div class="space-y-1.5" {
                        label for="expected_status" class="label" { "Expected HTTP status" }
                        input id="expected_status" name="expected_status" type="number" inputmode="numeric" value="200" min="100" max="599" class="input w-full";
                    }
                    div class="space-y-1.5" {
                        label for="interval_secs" class="label" { "Check interval in seconds" }
                        input id="interval_secs" name="interval_secs" type="number" inputmode="numeric" value="60" min="60" max="86400" class="input w-full";
                    }
                    div class="space-y-1.5" {
                        label for="auth_header" class="label" { "Authorization header, optional" }
                        input id="auth_header" name="auth_header" type="password" autocomplete="new-password" spellcheck="false" placeholder="Bearer …" class="input w-full";
                    }
                    div class="sm:col-span-2 flex justify-end" {
                        button type="submit" class="btn w-full sm:w-auto" { "Create monitor" }
                    }
                }
            }
        }
        } @else if org.role != "admin" {
            p class="text-sm text-muted-foreground" { "Only an organization admin can add a monitor." }
        } @else {
            p class="text-sm text-muted-foreground" { "This organization already has 10 monitors." }
        }

        section class="space-y-3" {
            div class="flex flex-wrap items-center justify-between gap-3" {
                nav class="bc-filter-group" aria-label="Filter monitors" {
                    a
                        href=(crate::routes::monitors::list_monitors())
                        class=(if query.enabled.is_none() { "bc-filter-tab bc-filter-tab-active" } else { "bc-filter-tab" })
                        aria-current=[if query.enabled.is_none() { Some("page") } else { None }]
                    {
                        "All"
                    }
                    a
                        href=(format!("{}?enabled=1", crate::routes::monitors::list_monitors()))
                        class=(if query.enabled == Some(1) { "bc-filter-tab bc-filter-tab-active" } else { "bc-filter-tab" })
                        aria-current=[if query.enabled == Some(1) { Some("page") } else { None }]
                    {
                        "Enabled"
                    }
                    a
                        href=(format!("{}?enabled=0", crate::routes::monitors::list_monitors()))
                        class=(if query.enabled == Some(0) { "bc-filter-tab bc-filter-tab-active" } else { "bc-filter-tab" })
                        aria-current=[if query.enabled == Some(0) { Some("page") } else { None }]
                    {
                        "Paused"
                    }
                }
            }

            @if page.items.is_empty() {
                div class="bc-panel px-6 py-10 text-center space-y-1.5 text-sm text-muted-foreground" {
                    @if query.enabled == Some(0) {
                        p class="font-semibold text-foreground" { "No paused monitors" }
                        p { "Pause any monitor from the list to temporarily stop scheduled checks." }
                    } @else if query.enabled == Some(1) {
                        p class="font-semibold text-foreground" { "No enabled monitors" }
                        p { "Resume a paused monitor or add an HTTP endpoint above." }
                    } @else {
                        p class="font-semibold text-foreground" { "No monitors yet" }
                        p { "Add an HTTP endpoint above to start 60-second checks." }
                    }
                }
            } @else {
                div class="sr-only" role="status" aria-live="polite" data-monitor-reorder-status="" {}
                div class="bc-panel bc-service-list" data-monitor-list="" {
                    @let can_reorder = page.items.len() > 1;
                    @for m in &page.items {
                        article id=(format!("monitor-row-{}", m.id))
                            class=(if can_reorder {
                                "bc-service-row bc-monitor-draggable flex flex-wrap items-center justify-between gap-4"
                            } else {
                                "bc-service-row flex flex-wrap items-center justify-between gap-4"
                            })
                            draggable=[if can_reorder { Some("true") } else { None }]
                            data-monitor-row=""
                            data-monitor-id=(m.id)
                            data-monitor-name=(m.name)
                            data-reorder-url=(crate::routes::monitors::reorder_monitor(&m.id))
                        {
                            div class="flex items-center gap-3 min-w-0 flex-1" {
                                @if can_reorder {
                                    span
                                        class="bc-drag-handle"
                                        role="button"
                                        tabindex="0"
                                        data-drag-handle=""
                                        title="Drag to reorder, or focus and use Up/Down arrow keys"
                                        aria-label=(format!("Reorder {}. Drag or use Up and Down arrow keys.", m.name))
                                    {
                                        (icon_grip_vertical("h-4 w-4"))
                                    }
                                }
                                div class="min-w-0 flex-1 space-y-1.5" {
                                    div class="flex flex-wrap items-center gap-2" {
                                        a href=(crate::routes::monitors::show_monitor(&m.id)) class="font-semibold text-foreground hover:underline break-words" {
                                            (m.name)
                                        }
                                        (status_badge(&m.status))
                                        (paused_badge(&m.id, m.enabled, false))
                                    }
                                    p class="text-xs text-muted-foreground font-mono break-all" {
                                        (m.method) " " (m.url)
                                    }
                                    div class="flex flex-wrap items-center gap-1.5" {
                                        @if let Some(ms) = m.last_latency_ms {
                                            span class="bc-meta-chip" { (ms) " ms" }
                                        }
                                        @if let Some(code) = m.last_status_code {
                                            span class="bc-meta-chip" { "HTTP " (code) }
                                        }
                                        span class="bc-meta-chip" { "Every " (m.interval_secs) "s" }
                                        a href=(crate::routes::status::visit_monitor(&m.slug))
                                            target="_blank"
                                            rel="noopener noreferrer"
                                            class="bc-meta-chip hover:text-foreground transition-colors"
                                        { "Visit" }
                                    }
                                }
                            }
                            div class="flex flex-wrap items-center gap-2" {
                                a href=(crate::routes::monitors::show_monitor(&m.id)) class="btn-outline btn-sm" { "Inspect" }
                                (toggle_monitor_form(&m.id, m.enabled, Some("list")))
                                @if let (true, Some(session)) = (org.can_administer(), session) {
                                    @let delete_path = crate::routes::monitors::delete_monitor(&m.id);
                                    button type="button"
                                        class="btn-destructive btn-sm"
                                        hx-delete=(delete_path)
                                        hx-headers=(delete_token_headers(ctx, &session.id, &delete_path))
                                        hx-confirm=(format!("Delete monitor {}?", m.name))
                                    { "Delete" }
                                }
                            }
                        }
                    }
                }
            }

            @if let Some(href) = next_href {
                div class="flex justify-end pt-2" {
                    a href=(href) class="btn-outline btn-sm" { "Next page" }
                }
            }
        }
        }
    };

    shell_themed(
        ctx,
        brand,
        &ShellNav::new(session, Some(org), crate::routes::monitors::list_monitors()),
        theme,
        "Monitors",
        flash,
        body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_monitor(
        app: &slabs::test::TestApp,
        name: &str,
        slug: &str,
        pos: f64,
        enabled: i64,
    ) -> String {
        let id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, ?, ?, 'https://example.com/health', 'GET', 200, 60, ?, 'up', 0, ?, 'usr_1', ?, ?)",
        )
        .bind(&id)
        .bind(name)
        .bind(slug)
        .bind(pos)
        .bind(enabled)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        id
    }

    #[tokio::test]
    async fn unauthenticated_request_is_rejected() {
        let app = crate::test_app().await;
        app.get("/monitors").await.assert_unauthorized();
    }

    #[tokio::test]
    async fn bearer_read_token_gets_json_and_session_gets_html() {
        let app = crate::test_app().await;
        seed_monitor(&app, "Core API", "core-api", 1.0, 1).await;

        let read_token = crate::org_bearer(&app, "usr_1", "org_beacon", "read").await;
        let json_res = app.get_with_bearer("/monitors", &read_token).await;
        json_res.assert_ok();
        let page: CursorPage<MonitorRow> = json_res.json();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].name, "Core API");
        assert!(!page.has_more);

        let cookie = app.acting_as("usr_1", "member").await;
        let single_html = app.get_with_cookie("/monitors", &cookie).await;
        single_html
            .assert_ok()
            .assert_contains("<!DOCTYPE html>")
            .assert_contains("Core API")
            .assert_contains("Only an organization admin can add a monitor.")
            .assert_contains("href=\"/go/core-api\" target=\"_blank\" rel=\"noopener noreferrer\"")
            .assert_contains("/toggle?from=list")
            .assert_contains(">Pause</button>");
        assert!(!single_html.text().contains("data-drag-handle"));
        assert!(!single_html.text().contains("draggable=\"true\""));

        seed_monitor(&app, "Paused API", "paused-api", 2.0, 0).await;
        let multi_html = app.get_with_cookie("/monitors", &cookie).await;
        multi_html
            .assert_ok()
            .assert_contains("Paused API")
            .assert_contains(">Resume</button>")
            .assert_contains("draggable=\"true\"")
            .assert_contains("data-drag-handle")
            .assert_contains("data-monitor-reorder-status");
        assert!(!multi_html.text().contains("data-reorder-btn"));
    }

    #[tokio::test]
    async fn bearer_tokens_only_reach_the_organization_they_were_created_in() {
        use axum::body::Body;
        use axum::http::{header, Method, Request};

        let app = crate::test_app().await;
        seed_monitor(&app, "Core API", "core-api", 1.0, 1).await;
        let north_monitor = seed_monitor(&app, "North API", "north-api", 2.0, 1).await;
        let north = id::new("org");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'North Ops', 'north-ops', ?)",
        )
        .bind(&north)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, 'usr_1', 'member', ?)",
        )
        .bind(&north)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query("UPDATE monitors SET organization_id = ? WHERE id = ?")
            .bind(&north)
            .bind(&north_monitor)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        // Create one token per organization through the real endpoint.
        let cookie = app.acting_as("usr_1", "member").await;
        let north_cookie = crate::with_org_cookie(&app, &cookie, &north);
        let mut tokens = Vec::new();
        for session_cookie in [&cookie, &north_cookie] {
            let res = app
                .post_json_with_cookie(
                    "/api/tokens",
                    session_cookie,
                    &serde_json::json!({ "description": "Lister", "permission": "read" }),
                )
                .await;
            res.assert_created();
            let body: serde_json::Value = res.json();
            tokens.push(body["token"].as_str().unwrap().to_string());
        }
        let [beacon_token, north_token] = <[String; 2]>::try_from(tokens).unwrap();

        let names = |page: CursorPage<MonitorRow>| -> Vec<String> {
            page.items.into_iter().map(|m| m.name).collect()
        };
        let beacon_page = app
            .get_with_bearer("/monitors", &beacon_token)
            .await
            .assert_ok()
            .json();
        assert_eq!(names(beacon_page), vec!["Core API".to_string()]);
        let north_page = app
            .get_with_bearer("/monitors", &north_token)
            .await
            .assert_ok()
            .json();
        assert_eq!(names(north_page), vec!["North API".to_string()]);

        // An organization cookie cannot move a Bearer token to another organization.
        let mixed = Request::builder()
            .method(Method::GET)
            .uri("/monitors")
            .header(header::AUTHORIZATION, format!("Bearer {north_token}"))
            .header(
                header::COOKIE,
                crate::with_org_cookie(&app, &cookie, "org_beacon"),
            )
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let mixed_page = app.request(mixed).await.assert_ok().json();
        assert_eq!(names(mixed_page), vec!["North API".to_string()]);

        // Leaving the organization ends the token's access there.
        sqlx::query(
            "DELETE FROM organization_members WHERE organization_id = ? AND user_id = 'usr_1'",
        )
        .bind(&north)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        app.get_with_bearer("/monitors", &north_token)
            .await
            .assert_forbidden();
        app.get_with_bearer("/monitors", &beacon_token)
            .await
            .assert_ok();

        // A token with no organization binding never falls back to a membership.
        let unbound = app
            .ctx
            .auth
            .issue_access_token("usr_1", "member", "Unbound", "read")
            .await
            .unwrap();
        app.get_with_bearer("/monitors", &unbound.token)
            .await
            .assert_forbidden();
    }

    #[tokio::test]
    async fn cursor_pagination_and_enabled_filter_work() {
        let app = crate::test_app().await;
        seed_monitor(&app, "First", "first", 1.0, 1).await;
        seed_monitor(&app, "Second", "second", 2.0, 1).await;
        seed_monitor(&app, "Third", "third", 3.0, 1).await;
        seed_monitor(&app, "Paused", "paused", 4.0, 0).await;

        let token = crate::org_bearer(&app, "usr_1", "org_beacon", "read").await;

        let p1: CursorPage<MonitorRow> = app
            .get_with_bearer("/monitors?enabled=1&limit=2", &token)
            .await
            .assert_ok()
            .json();
        assert_eq!(p1.items.len(), 2);
        assert_eq!(p1.items[0].name, "First");
        assert_eq!(p1.items[1].name, "Second");
        assert!(p1.has_more);
        let cursor = p1.next_cursor.expect("expected next_cursor");

        let p2: CursorPage<MonitorRow> = app
            .get_with_bearer(
                &format!("/monitors?enabled=1&limit=2&cursor={cursor}"),
                &token,
            )
            .await
            .assert_ok()
            .json();
        assert_eq!(p2.items.len(), 1);
        assert_eq!(p2.items[0].name, "Third");
        assert!(!p2.has_more);
        assert!(p2.next_cursor.is_none());
    }

    #[tokio::test]
    async fn disclosure_card_renders_toggle_icons_without_form_button() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_admin", "admin").await;

        let resp = app.get_with_cookie("/monitors", &cookie).await;
        resp.assert_ok()
            .assert_contains("bc-disclosure-icon")
            .assert_contains("h-4 w-4 bc-disclosure-open")
            .assert_contains("h-4 w-4 bc-disclosure-close")
            .assert_contains(">Add monitor</p>");
        let html = resp.text();
        assert!(!html.contains("+ Add monitor"));
        assert!(!html.contains("Open form"));
        assert!(!html.contains("Close form"));
    }

    #[tokio::test]
    async fn filter_group_renders_above_list_with_consistent_tabs_and_active_state() {
        let app = crate::test_app().await;
        seed_monitor(&app, "Core API", "core-api", 1.0, 1).await;
        seed_monitor(&app, "Paused API", "paused-api", 2.0, 0).await;
        let cookie = app.acting_as("usr_admin", "admin").await;

        let all_html = app
            .get_with_cookie("/monitors", &cookie)
            .await
            .assert_ok()
            .text();
        let disclosure_pos = all_html.find("bc-disclosure").unwrap();
        let filter_pos = all_html.find("aria-label=\"Filter monitors\"").unwrap();
        let list_pos = all_html.find("data-monitor-list").unwrap();
        assert!(disclosure_pos < filter_pos && filter_pos < list_pos);
        assert!(all_html.contains("nav class=\"bc-filter-group\" aria-label=\"Filter monitors\""));
        assert!(all_html.contains("href=\"/monitors\" class=\"bc-filter-tab bc-filter-tab-active\" aria-current=\"page\">All</a>"));
        assert!(
            all_html.contains("href=\"/monitors?enabled=1\" class=\"bc-filter-tab\">Enabled</a>")
        );
        assert!(
            all_html.contains("href=\"/monitors?enabled=0\" class=\"bc-filter-tab\">Paused</a>")
        );

        let enabled_html = app
            .get_with_cookie("/monitors?enabled=1", &cookie)
            .await
            .assert_ok()
            .text();
        assert!(enabled_html.contains("href=\"/monitors\" class=\"bc-filter-tab\">All</a>"));
        assert!(enabled_html.contains("href=\"/monitors?enabled=1\" class=\"bc-filter-tab bc-filter-tab-active\" aria-current=\"page\">Enabled</a>"));
        assert!(enabled_html
            .contains("href=\"/monitors?enabled=0\" class=\"bc-filter-tab\">Paused</a>"));

        let paused_html = app
            .get_with_cookie("/monitors?enabled=0", &cookie)
            .await
            .assert_ok()
            .text();
        assert!(paused_html.contains("href=\"/monitors\" class=\"bc-filter-tab\">All</a>"));
        assert!(paused_html
            .contains("href=\"/monitors?enabled=1\" class=\"bc-filter-tab\">Enabled</a>"));
        assert!(paused_html.contains("href=\"/monitors?enabled=0\" class=\"bc-filter-tab bc-filter-tab-active\" aria-current=\"page\">Paused</a>"));
    }
}
