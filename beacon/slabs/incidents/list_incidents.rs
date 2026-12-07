use axum::extract::State;
use axum::http::HeaderMap;
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    format_timestamp, icon_minus, icon_plus, load_brand, load_brand_for_org, resolve_theme,
    severity_badge, shell_themed_with_seo, status_badge, Brand, ShellNav,
};
use crate::discovered_slabs::_organizations::{
    resolve_viewer_scope, CurrentOrganization, ViewerScope,
};
use crate::discovered_slabs::_seo::{build_incidents_list_seo, IncidentsListSeoInput};

pub fn slab() -> SlabDef {
    SlabDef::get("/incidents", handle)
        .name("incidents.list")
        .summary("List status incidents sorted by last update with ongoing filter, FTS5 search, and cursor pagination")
        .public()
}

#[derive(Debug, Deserialize)]
struct IncidentListQuery {
    q: Option<String>,
    status: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
struct IncidentRow {
    id: String,
    monitor_id: Option<String>,
    title: String,
    slug: String,
    severity: String,
    status: String,
    body_md: String,
    version: i64,
    acknowledged_by: Option<String>,
    acknowledged_at: Option<String>,
    resolved_at: Option<String>,
    created_by: String,
    created_at: String,
    updated_at: String,
}

fn is_ongoing_filter(status: Option<&str>) -> bool {
    status
        .map(str::trim)
        .is_some_and(|s| s.eq_ignore_ascii_case("ongoing"))
}

fn encode_cursor(inc: &IncidentRow) -> String {
    format!("{}|{}", inc.updated_at, inc.id)
}

fn parse_cursor(raw: Option<&str>) -> Option<(String, String)> {
    let trimmed = raw?.trim();
    let (updated_at, id) = trimmed.split_once('|')?;
    if updated_at.is_empty() || id.is_empty() {
        return None;
    }
    Some((updated_at.to_string(), id.to_string()))
}

fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else if byte == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn build_incidents_href(
    ongoing_only: bool,
    search_query: Option<&str>,
    cursor: Option<&str>,
) -> String {
    let base = crate::routes::incidents::list_incidents();
    let mut params = Vec::new();
    if ongoing_only {
        params.push("status=ongoing".to_string());
    }
    if let Some(q) = search_query.map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("q={}", encode_query_component(q)));
    }
    if let Some(cur) = cursor.map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("cursor={}", encode_query_component(cur)));
    }
    if params.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", params.join("&"))
    }
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    headers: HeaderMap,
    SlabQuery(query): SlabQuery<IncidentListQuery>,
) -> SlabResult<(CookieJar, HtmlOrJson<CursorPage<IncidentRow>>)> {
    let pagination = Pagination {
        cursor: query.cursor.clone(),
        limit: query.limit,
    };
    let page_limit = pagination.clamped_limit(20, 100);
    let fetch_limit = pagination.fetch_limit(20, 100);
    let limit_usize = usize::try_from(page_limit).unwrap_or(20);
    let cursor = parse_cursor(pagination.cursor.as_deref());
    let ongoing_only = is_ongoing_filter(query.status.as_deref());

    let bounded_q = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect::<String>());
    if bounded_q.is_some() {
        ctx.rate_limit.check_in("incident_search", &ip, 30, 60)?;
    }

    let viewer = resolve_viewer_scope(&ctx, &jar, &headers).await?;
    let scoped_org_id = viewer.organization_id();

    let fts_match = bounded_q.as_deref().and_then(slabs::db::fts5_query);

    let (ongoing_count, rows): (i64, Vec<IncidentRow>) = if let Some(org_id) = scoped_org_id {
        let (ongoing_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM status_incidents WHERE organization_id = ? AND status != 'resolved'",
        )
        .bind(org_id)
        .fetch_one(ctx.db.reader())
        .await?;

        let rows: Vec<IncidentRow> = match (fts_match.as_deref(), ongoing_only, cursor) {
            (Some(fts_q), true, cursor_pair) => {
                let cursor_updated = cursor_pair.as_ref().map(|(u, _)| u.as_str());
                let cursor_id = cursor_pair.as_ref().map(|(_, id)| id.as_str());
                // slabs:allow-scan: FTS5 virtual table index lookup
                sqlx::query_as(
                    "SELECT i.id, i.monitor_id, i.title, i.slug, i.severity, i.status, i.body_md, \
                            i.version, i.acknowledged_by, i.acknowledged_at, i.resolved_at, \
                            i.created_by, i.created_at, i.updated_at \
                     FROM status_incidents i \
                     INNER JOIN status_incidents_fts ON status_incidents_fts.incident_id = i.id \
                     WHERE status_incidents_fts MATCH ? \
                       AND i.organization_id = ? \
                       AND i.status != 'resolved' \
                       AND (? IS NULL OR (i.updated_at, i.id) < (?, ?)) \
                     ORDER BY i.updated_at DESC, i.id DESC \
                     LIMIT ?",
                )
                .bind(fts_q)
                .bind(org_id)
                .bind(cursor_updated)
                .bind(cursor_updated)
                .bind(cursor_id)
                .bind(fetch_limit)
                .fetch_all(ctx.db.reader())
                .await?
            }
            (Some(fts_q), false, cursor_pair) => {
                let cursor_updated = cursor_pair.as_ref().map(|(u, _)| u.as_str());
                let cursor_id = cursor_pair.as_ref().map(|(_, id)| id.as_str());
                // slabs:allow-scan: FTS5 virtual table index lookup
                sqlx::query_as(
                    "SELECT i.id, i.monitor_id, i.title, i.slug, i.severity, i.status, i.body_md, \
                            i.version, i.acknowledged_by, i.acknowledged_at, i.resolved_at, \
                            i.created_by, i.created_at, i.updated_at \
                     FROM status_incidents i \
                     INNER JOIN status_incidents_fts ON status_incidents_fts.incident_id = i.id \
                     WHERE status_incidents_fts MATCH ? \
                       AND i.organization_id = ? \
                       AND (? IS NULL OR (i.updated_at, i.id) < (?, ?)) \
                     ORDER BY i.updated_at DESC, i.id DESC \
                     LIMIT ?",
                )
                .bind(fts_q)
                .bind(org_id)
                .bind(cursor_updated)
                .bind(cursor_updated)
                .bind(cursor_id)
                .bind(fetch_limit)
                .fetch_all(ctx.db.reader())
                .await?
            }
            (None, true, Some((cursor_updated, cursor_id))) => {
                sqlx::query_as(
                    "SELECT id, monitor_id, title, slug, severity, status, body_md, \
                            version, acknowledged_by, acknowledged_at, resolved_at, \
                            created_by, created_at, updated_at \
                     FROM status_incidents \
                     WHERE organization_id = ? \
                       AND status != 'resolved' \
                       AND (updated_at, id) < (?, ?) \
                     ORDER BY updated_at DESC, id DESC \
                     LIMIT ?",
                )
                .bind(org_id)
                .bind(&cursor_updated)
                .bind(&cursor_id)
                .bind(fetch_limit)
                .fetch_all(ctx.db.reader())
                .await?
            }
            (None, true, None) => {
                sqlx::query_as(
                    "SELECT id, monitor_id, title, slug, severity, status, body_md, \
                            version, acknowledged_by, acknowledged_at, resolved_at, \
                            created_by, created_at, updated_at \
                     FROM status_incidents \
                     WHERE organization_id = ? \
                       AND status != 'resolved' \
                     ORDER BY updated_at DESC, id DESC \
                     LIMIT ?",
                )
                .bind(org_id)
                .bind(fetch_limit)
                .fetch_all(ctx.db.reader())
                .await?
            }
            (None, false, Some((cursor_updated, cursor_id))) => {
                sqlx::query_as(
                    "SELECT id, monitor_id, title, slug, severity, status, body_md, \
                            version, acknowledged_by, acknowledged_at, resolved_at, \
                            created_by, created_at, updated_at \
                     FROM status_incidents \
                     WHERE organization_id = ? \
                       AND (updated_at, id) < (?, ?) \
                     ORDER BY updated_at DESC, id DESC \
                     LIMIT ?",
                )
                .bind(org_id)
                .bind(&cursor_updated)
                .bind(&cursor_id)
                .bind(fetch_limit)
                .fetch_all(ctx.db.reader())
                .await?
            }
            (None, false, None) => {
                sqlx::query_as(
                    "SELECT id, monitor_id, title, slug, severity, status, body_md, \
                            version, acknowledged_by, acknowledged_at, resolved_at, \
                            created_by, created_at, updated_at \
                     FROM status_incidents \
                     WHERE organization_id = ? \
                     ORDER BY updated_at DESC, id DESC \
                     LIMIT ?",
                )
                .bind(org_id)
                .bind(fetch_limit)
                .fetch_all(ctx.db.reader())
                .await?
            }
        };
        (ongoing_count, rows)
    } else {
        (0, Vec::new())
    };

    let page = CursorPage::from_rows(rows, limit_usize, encode_cursor);
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = match &viewer {
        ViewerScope::Organization { org, .. } => load_brand_for_org(&ctx, org).await,
        ViewerScope::NoOrganization { .. } => Brand::app_default(),
        ViewerScope::PublicDefault => load_brand(&ctx).await,
    };

    let view = IncidentListView {
        headers: &headers,
        query: &query,
        ongoing_only,
        ongoing_count,
        page: &page,
    };

    let response = HtmlOrJson::negotiate(
        &headers,
        || {
            render_page(
                &ctx,
                &brand,
                viewer.session(),
                viewer.org(),
                theme,
                flash.as_ref(),
                &view,
            )
        },
        || page.clone(),
    );
    Ok((jar, response))
}

struct IncidentListView<'a> {
    headers: &'a HeaderMap,
    query: &'a IncidentListQuery,
    ongoing_only: bool,
    ongoing_count: i64,
    page: &'a CursorPage<IncidentRow>,
}

fn render_page(
    ctx: &AppCtx,
    brand: &Brand,
    session: Option<&Session>,
    org: Option<&CurrentOrganization>,
    theme: Theme,
    flash: Option<&Flash>,
    view: &IncidentListView<'_>,
) -> Markup {
    let ongoing_only = view.ongoing_only;
    let ongoing_count = view.ongoing_count;
    let page = view.page;
    let search_val = view.query.q.as_deref().unwrap_or("");
    let all_href = build_incidents_href(false, Some(search_val), None);
    let ongoing_href = build_incidents_href(true, Some(search_val), None);
    let next_href = page
        .next_cursor
        .as_deref()
        .map(|cur| build_incidents_href(ongoing_only, Some(search_val), Some(cur)));

    let has_cursor = view
        .query
        .cursor
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let incident_items: Vec<(&str, &str)> = page
        .items
        .iter()
        .map(|inc| (inc.id.as_str(), inc.title.as_str()))
        .collect();
    let seo = build_incidents_list_seo(
        ctx,
        view.headers,
        &IncidentsListSeoInput {
            site_name: &brand.site_name,
            tagline: &brand.tagline,
            ongoing_only,
            has_search: !search_val.trim().is_empty(),
            has_cursor,
            ongoing_count,
            items: &incident_items,
            is_authenticated: session.is_some(),
        },
    );

    let body = maud! {
        div class="space-y-2" {
            @if session.is_none() {
                nav aria-label="Breadcrumb" {
                    ol class="bc-breadcrumb" {
                        li {
                            a href=(crate::routes::status::show_home()) class="hover:text-foreground transition-colors" { "Home" }
                        }
                        li aria-hidden="true" { "/" }
                        li aria-current="page" class="text-foreground font-medium" { "Incidents" }
                    }
                }
            }
            div {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Incidents" }
                p class="text-sm text-muted-foreground mt-1" {
                    "Open and resolved incident reports."
                }
            }
        }

        @if session.is_some() && org.is_some() {
            details class="card bc-disclosure" {
                summary class="cursor-pointer flex items-center gap-3.5" {
                    span class="bc-disclosure-icon" aria-hidden="true" {
                        (icon_plus("h-4 w-4 bc-disclosure-open"))
                        (icon_minus("h-4 w-4 bc-disclosure-close"))
                    }
                    div class="space-y-0.5 min-w-0" {
                        p class="text-base font-semibold leading-snug tracking-[-0.015em] text-foreground" { "Declare incident" }
                        p class="text-xs font-normal text-muted-foreground" { "Publish a status incident and alert subscribed webhooks." }
                    }
                }
                section {
                    form method="post" action=(crate::routes::incidents::create_incident()) class="space-y-4" {
                        div class="grid grid-cols-1 sm:grid-cols-3 gap-4" {
                            div class="sm:col-span-2 space-y-1.5" {
                                label for="title" class="label" { "Title" }
                                input id="title" name="title" type="text" required placeholder="Elevated API latency in us-east" class="input w-full";
                            }
                            div class="space-y-1.5" {
                                label for="severity" class="label" { "Severity" }
                                select id="severity" name="severity" class="select w-full" {
                                    option value="minor" { "Minor" }
                                    option value="major" selected { "Major" }
                                    option value="critical" { "Critical" }
                                }
                            }
                        }
                        div class="space-y-1.5" {
                            label for="body_md" class="label" { "Initial update in Markdown" }
                            textarea id="body_md" name="body_md" rows="3" required placeholder="Investigating elevated 5xx error rates…" class="textarea w-full" {}
                        }
                        div class="flex justify-end" {
                            button type="submit" class="btn" { "Declare incident" }
                        }
                    }
                }
            }
        }

        section class="space-y-3" {
            div class="flex flex-wrap items-center justify-between gap-3" {
                nav class="bc-filter-group" aria-label="Filter incidents" {
                    a
                        href=(all_href)
                        class=(if ongoing_only { "bc-filter-tab" } else { "bc-filter-tab bc-filter-tab-active" })
                        aria-current=[if ongoing_only { None } else { Some("page") }]
                    {
                        "All"
                    }
                    a
                        href=(ongoing_href)
                        class=(if ongoing_only { "bc-filter-tab bc-filter-tab-active" } else { "bc-filter-tab" })
                        aria-current=[if ongoing_only { Some("page") } else { None }]
                    {
                        @if ongoing_count > 0 {
                            span class="beacon-dot beacon-dot-down" aria-hidden="true" {}
                        }
                        span { "Ongoing" }
                        @if ongoing_count > 0 {
                            span class="bc-filter-count" { (ongoing_count) }
                        }
                    }
                }
                form method="get" action=(crate::routes::incidents::list_incidents()) class="flex flex-wrap items-center gap-2 w-full sm:w-auto sm:ml-auto" role="search" {
                    @if ongoing_only {
                        input type="hidden" name="status" value="ongoing";
                    }
                    label for="incident-search" class="sr-only" { "Search incidents" }
                    input id="incident-search" type="search" name="q" value=(search_val) placeholder="Search incidents…" class="input flex-1 min-w-0 sm:w-64 sm:flex-none";
                    button type="submit" class="btn-outline btn-sm" { "Search" }
                    @if !search_val.trim().is_empty() {
                        a href=(build_incidents_href(ongoing_only, None, None)) class="badge-outline hover:bg-accent" { "Clear" }
                    }
                }
            }

            @if page.items.is_empty() {
                div class="bc-panel px-6 py-10 text-center space-y-2 text-sm text-muted-foreground" {
                    @if !search_val.trim().is_empty() {
                        @if ongoing_only {
                            p { "No ongoing incidents matched \"" (search_val.trim()) "\"." }
                            div class="flex flex-wrap items-center justify-center gap-2 pt-1" {
                                a href=(build_incidents_href(true, None, None)) class="btn-outline btn-sm" { "Clear search" }
                                a href=(build_incidents_href(false, Some(search_val), None)) class="btn-outline btn-sm" { "Show all incidents" }
                            }
                        } @else {
                            p { "No incidents matched \"" (search_val.trim()) "\"." }
                            a href=(build_incidents_href(false, None, None)) class="btn-outline btn-sm mt-2" { "Clear search" }
                        }
                    } @else if ongoing_only {
                        p class="font-semibold text-foreground" { "No ongoing incidents" }
                        p { "No incidents are open right now." }
                        div class="pt-1" {
                            a href=(build_incidents_href(false, None, None)) class="btn-outline btn-sm" { "Show all incidents" }
                        }
                    } @else {
                        p class="font-semibold text-foreground" { "No incidents recorded" }
                        p { "No incidents have been posted." }
                    }
                }
            } @else {
                div class="bc-panel bc-service-list" {
                    @for inc in &page.items {
                        @let is_ongoing = inc.status != "resolved";
                        @let row_cls = if is_ongoing {
                            "bc-service-row bc-incident-row-ongoing flex flex-wrap items-start justify-between gap-4"
                        } else {
                            "bc-service-row flex flex-wrap items-start justify-between gap-4"
                        };
                        @let show_updated = inc.updated_at != inc.created_at
                            && inc.acknowledged_at.as_deref() != Some(inc.updated_at.as_str())
                            && inc.resolved_at.as_deref() != Some(inc.updated_at.as_str());
                        article class=(row_cls) data-incident-status=(inc.status) {
                            div class="space-y-1.5 min-w-0 flex-1" {
                                div class="flex flex-wrap items-center gap-2" {
                                    h2 class="text-sm font-semibold text-foreground break-words" {
                                        a href=(crate::routes::incidents::show_incident(&inc.id)) class="hover:underline" {
                                            (inc.title)
                                        }
                                    }
                                    @if is_ongoing {
                                        (status_badge(&inc.status))
                                    }
                                    (severity_badge(&inc.severity))
                                }
                                ul class="bc-incident-events" aria-label="Incident events" {
                                    li class="bc-incident-event" {
                                        span class="bc-event-dot bc-event-dot-opened" aria-hidden="true" {}
                                        span class="bc-event-label" { "Opened" }
                                        (format_timestamp(&inc.created_at))
                                    }
                                    @if let Some(ref ack) = inc.acknowledged_at {
                                        li class="bc-incident-event" {
                                            span class="bc-event-dot bc-event-dot-ack" aria-hidden="true" {}
                                            span class="bc-event-label" { "Acknowledged" }
                                            (format_timestamp(ack))
                                        }
                                    }
                                    @if show_updated {
                                        li class="bc-incident-event" {
                                            span class="bc-event-dot bc-event-dot-updated" aria-hidden="true" {}
                                            span class="bc-event-label" { "Updated" }
                                            (format_timestamp(&inc.updated_at))
                                        }
                                    }
                                    @if let Some(ref resolved) = inc.resolved_at {
                                        li class="bc-incident-event" {
                                            span class="bc-event-dot bc-event-dot-resolved" aria-hidden="true" {}
                                            span class="bc-event-label" { "Resolved" }
                                            (format_timestamp(resolved))
                                        }
                                    }
                                }
                            }
                            a href=(crate::routes::incidents::show_incident(&inc.id)) class="btn-outline btn-sm" {
                                "View"
                            }
                        }
                    }
                }
            }

            @if let Some(href) = next_href {
                div class="flex justify-end pt-2" {
                    a href=(href) class="btn-outline btn-sm" { "Older incidents" }
                }
            }
        }
    };

    shell_themed_with_seo(
        ctx,
        brand,
        &ShellNav::new(session, org, crate::routes::incidents::list_incidents())
            .section("Incidents"),
        theme,
        &seo,
        flash,
        body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };

    async fn seed_incident(app: &slabs::test::TestApp, id: &str, title: &str, body_md: &str) {
        let now = app.ctx.clock.now_rfc3339();
        let slug_val = slug::slugify(title);
        let fp = fingerprint(&["incident", "global", &slug_val]);
        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, \
             fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, ?, ?, 'major', 'investigating', ?, ?, 1, 'usr_1', ?, ?)",
        )
        .bind(id)
        .bind(title)
        .bind(&slug_val)
        .bind(body_md)
        .bind(&fp)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn fts5_search_matches_title_and_body_and_excludes_unrelated() {
        let app = crate::test_app().await;
        seed_incident(
            &app,
            "inc_01",
            "PostgreSQL replication lag",
            "Read replicas fell behind by 45 seconds.",
        )
        .await;
        seed_incident(
            &app,
            "inc_02",
            "CDN cache purge delay",
            "Edge invalidations taking longer than normal.",
        )
        .await;

        let req = Request::builder()
            .method(Method::GET)
            .uri("/incidents?q=replication")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let resp = app.request(req).await;
        resp.assert_ok();
        let page: CursorPage<IncidentRow> = resp.json();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "inc_01");

        let html_resp = app.get("/incidents?q=invalidation").await;
        html_resp
            .assert_ok()
            .assert_contains("CDN cache purge delay");
        assert!(!html_resp.text().contains("PostgreSQL replication lag"));
    }

    #[tokio::test]
    async fn json_negotiation_and_cursor_pagination_work() {
        let app = crate::test_app().await;
        seed_incident(&app, "inc_001", "Incident One", "Details one").await;
        seed_incident(&app, "inc_002", "Incident Two", "Details two").await;
        seed_incident(&app, "inc_003", "Incident Three", "Details three").await;

        let req1 = Request::builder()
            .method(Method::GET)
            .uri("/incidents?limit=2")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let p1: CursorPage<IncidentRow> = app.request(req1).await.assert_ok().json();
        assert_eq!(p1.items.len(), 2);
        assert_eq!(p1.items[0].id, "inc_003");
        assert_eq!(p1.items[1].id, "inc_002");
        assert!(p1.has_more);
        let cur = p1.next_cursor.expect("expected next_cursor");

        let req2 = Request::builder()
            .method(Method::GET)
            .uri(format!(
                "/incidents?limit=2&cursor={}",
                encode_query_component(&cur)
            ))
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let p2: CursorPage<IncidentRow> = app.request(req2).await.assert_ok().json();
        assert_eq!(p2.items.len(), 1);
        assert_eq!(p2.items[0].id, "inc_001");
        assert!(!p2.has_more);
    }

    #[tokio::test]
    async fn sorts_incidents_by_last_updated_descending_with_cursor_pagination() {
        let app = crate::test_app().await;
        let rows = [
            (
                "inc_01",
                "Oldest created, updated last",
                "resolved",
                "2026-12-01T10:00:00Z",
                "2026-12-05T12:00:00Z",
                Some("2026-12-01T11:00:00Z"),
            ),
            (
                "inc_02",
                "Middle created, updated second",
                "monitoring",
                "2026-12-02T10:00:00Z",
                "2026-12-04T12:00:00Z",
                None,
            ),
            (
                "inc_03",
                "Newest created, never updated",
                "investigating",
                "2026-12-03T10:00:00Z",
                "2026-12-03T10:00:00Z",
                None,
            ),
        ];

        for (id, title, status, created_at, updated_at, resolved_at) in rows {
            let slug_val = slug::slugify(title);
            let fp = fingerprint(&["incident", "global", &slug_val]);
            sqlx::query(
                "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, \
                 fingerprint, version, created_by, resolved_at, created_at, updated_at) \
                 VALUES (?, ?, ?, 'major', ?, 'Incident body', ?, 1, 'usr_1', ?, ?, ?)",
            )
            .bind(id)
            .bind(title)
            .bind(&slug_val)
            .bind(status)
            .bind(&fp)
            .bind(resolved_at)
            .bind(created_at)
            .bind(updated_at)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        let req1 = Request::builder()
            .method(Method::GET)
            .uri("/incidents?limit=2")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let p1: CursorPage<IncidentRow> = app.request(req1).await.assert_ok().json();
        assert_eq!(p1.items.len(), 2);
        assert_eq!(p1.items[0].id, "inc_01");
        assert_eq!(p1.items[1].id, "inc_02");
        assert!(p1.has_more);
        let cur = p1.next_cursor.expect("expected next_cursor");

        let req2 = Request::builder()
            .method(Method::GET)
            .uri(format!(
                "/incidents?limit=2&cursor={}",
                encode_query_component(&cur)
            ))
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let p2: CursorPage<IncidentRow> = app.request(req2).await.assert_ok().json();
        assert_eq!(p2.items.len(), 1);
        assert_eq!(p2.items[0].id, "inc_03");
        assert!(!p2.has_more);

        let html = app.get("/incidents").await.assert_ok().text();
        let pos_first = html.find("Oldest created, updated last").unwrap();
        let pos_second = html.find("Middle created, updated second").unwrap();
        let pos_third = html.find("Newest created, never updated").unwrap();
        assert!(pos_first < pos_second && pos_second < pos_third);
        assert!(html.contains("bc-event-dot-updated"));
    }

    #[tokio::test]
    async fn ongoing_filter_shows_only_open_incidents_and_styles_ongoing_rows() {
        let app = crate::test_app().await;
        let rows = [
            (
                "inc_res",
                "Resolved API outage",
                "resolved",
                "API recovered completely.",
                "2026-12-05T14:00:00Z",
                Some("2026-12-05T14:00:00Z"),
            ),
            (
                "inc_inv",
                "Ongoing API latency",
                "investigating",
                "API latency spike under investigation.",
                "2026-12-05T13:00:00Z",
                None,
            ),
            (
                "inc_mon",
                "Ongoing database failover",
                "monitoring",
                "Monitoring replica recovery.",
                "2026-12-05T15:00:00Z",
                None,
            ),
        ];

        for (id, title, status, body_md, updated_at, resolved_at) in rows {
            let slug_val = slug::slugify(title);
            let fp = fingerprint(&["incident", "global", &slug_val]);
            sqlx::query(
                "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, \
                 fingerprint, version, created_by, resolved_at, created_at, updated_at) \
                 VALUES (?, ?, ?, 'major', ?, ?, ?, 1, 'usr_1', ?, '2026-12-05T10:00:00Z', ?)",
            )
            .bind(id)
            .bind(title)
            .bind(&slug_val)
            .bind(status)
            .bind(body_md)
            .bind(&fp)
            .bind(resolved_at)
            .bind(updated_at)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        let ongoing_json_req = Request::builder()
            .method(Method::GET)
            .uri("/incidents?status=ongoing")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let ongoing_page: CursorPage<IncidentRow> =
            app.request(ongoing_json_req).await.assert_ok().json();
        assert_eq!(ongoing_page.items.len(), 2);
        assert_eq!(ongoing_page.items[0].id, "inc_mon");
        assert_eq!(ongoing_page.items[1].id, "inc_inv");

        let ongoing_search_req = Request::builder()
            .method(Method::GET)
            .uri("/incidents?status=ongoing&q=API")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let ongoing_search: CursorPage<IncidentRow> =
            app.request(ongoing_search_req).await.assert_ok().json();
        assert_eq!(ongoing_search.items.len(), 1);
        assert_eq!(ongoing_search.items[0].id, "inc_inv");

        let ongoing_html = app
            .get("/incidents?status=ongoing")
            .await
            .assert_ok()
            .text();
        assert!(ongoing_html.contains("Ongoing database failover"));
        assert!(ongoing_html.contains("Ongoing API latency"));
        assert!(!ongoing_html.contains("Resolved API outage"));
        assert!(ongoing_html.contains("bc-incident-row-ongoing"));
        assert!(ongoing_html.contains("name=\"status\" value=\"ongoing\""));
        assert!(ongoing_html.contains("bc-filter-count\">2<"));

        // All view highlights only ongoing rows and leaves resolved rows untinted.
        let all_html = app.get("/incidents").await.assert_ok().text();
        assert_eq!(all_html.matches("bc-incident-row-ongoing").count(), 2);
        assert!(all_html.contains("data-incident-status=\"resolved\""));
        let filters_at = all_html
            .find("aria-label=\"Filter incidents\"")
            .expect("filter nav");
        let search_at = all_html
            .find("id=\"incident-search\"")
            .expect("incident search");
        let list_at = all_html.find("bc-service-list").expect("incident list");
        assert!(
            filters_at < search_at && search_at < list_at,
            "search sits on the filter row, above the incident list"
        );
    }

    #[tokio::test]
    async fn ongoing_filter_empty_state_offers_link_to_all_incidents() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let fp = fingerprint(&["incident", "global", "only-resolved"]);
        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, \
             fingerprint, version, created_by, resolved_at, created_at, updated_at) \
             VALUES ('inc_only_res', 'Old resolved outage', 'old-resolved-outage', 'minor', 'resolved', \
             'Recovered.', ?, 2, 'usr_1', ?, ?, ?)",
        )
        .bind(&fp)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let html = app
            .get("/incidents?status=ongoing")
            .await
            .assert_ok()
            .text();
        assert!(html.contains("No ongoing incidents"));
        assert!(html.contains("No incidents are open right now."));
        assert!(html.contains("Show all incidents"));
        assert!(!html.contains("Old resolved outage"));
    }

    #[tokio::test]
    async fn resolved_incidents_omit_redundant_status_pill_and_keep_severity_badge() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let fp = fingerprint(&["incident", "global", "resolved-incident"]);
        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, \
             fingerprint, version, created_by, resolved_at, created_at, updated_at) \
             VALUES ('inc_res', 'Resolved outage', 'resolved-outage', 'major', 'resolved', \
             'Recovered.', ?, 2, 'usr_1', ?, ?, ?)",
        )
        .bind(&fp)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let resolved_html = app.get("/incidents?q=Resolved").await.assert_ok().text();
        assert!(resolved_html.contains("Resolved outage"));
        assert!(resolved_html.contains("severity-badge severity-major"));
        assert!(resolved_html.contains("bc-event-dot-resolved"));
        assert!(!resolved_html.contains("pill-resolved"));
        assert!(!resolved_html.contains("bc-incident-row-ongoing"));

        seed_incident(
            &app,
            "inc_open",
            "Active outage",
            "Still investigating root cause.",
        )
        .await;
        let open_html = app.get("/incidents?q=Active").await.assert_ok().text();
        assert!(open_html.contains("Active outage"));
        assert!(open_html.contains("Investigating"));
        assert!(open_html.contains("severity-badge severity-major"));
        assert!(open_html.contains("bc-incident-row-ongoing"));
    }

    #[tokio::test]
    async fn authenticated_disclosure_card_renders_toggle_icons_without_form_button() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        let resp = app.get_with_cookie("/incidents", &cookie).await;
        resp.assert_ok()
            .assert_contains("bc-disclosure-icon")
            .assert_contains("h-4 w-4 bc-disclosure-open")
            .assert_contains("h-4 w-4 bc-disclosure-close")
            .assert_contains(">Declare incident</p>");
        let html = resp.text();
        assert!(!html.contains("+ Declare incident"));
        assert!(!html.contains("Open form"));
        assert!(!html.contains("Close form"));
    }

    #[tokio::test]
    async fn bearer_incidents_request_scopes_to_token_organization_and_rejects_invalid_token() {
        let app = crate::test_app().await;
        seed_incident(
            &app,
            "inc_default_only",
            "Default Org Incident",
            "Default details.",
        )
        .await;

        let signup = app
            .post_form(
                "/signup",
                "name=Token+Admin&organization_name=Token+Inc+Org&email=tok-inc@example.com&password=strong-password-1",
            )
            .await;
        let cookie = signup.session_cookie().expect("session cookie");

        let token_res = app
            .post_json_with_cookie(
                "/api/tokens",
                &cookie,
                &serde_json::json!({
                    "description": "Read incidents",
                    "permission": "read",
                }),
            )
            .await;
        token_res.assert_created();
        let token = token_res.json::<serde_json::Value>()["token"]
            .as_str()
            .unwrap()
            .to_string();

        app.post_plain_form_with_cookie(
            "/incidents",
            &cookie,
            "title=Token+Org+Outage&severity=major&body_md=Private+org+outage.",
        )
        .await;

        let req = Request::builder()
            .method(Method::GET)
            .uri("/incidents")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let page: CursorPage<IncidentRow> = app.request(req).await.assert_ok().json();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].title, "Token Org Outage");

        let bad_req = Request::builder()
            .method(Method::GET)
            .uri("/incidents")
            .header(header::AUTHORIZATION, "Bearer slb_invalid_token")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        app.request(bad_req).await.assert_unauthorized();
    }

    #[tokio::test]
    async fn incidents_list_sets_canonical_only_on_the_indexable_base_view() {
        let app =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;
        seed_incident(
            &app,
            "inc_seo_1",
            "CDN cache stall",
            "Edge POP cache stalled for 4 minutes.",
        )
        .await;

        let base_html = app.get("/incidents").await.assert_ok().text();
        assert!(base_html.contains("<title>Incident history · Beacon Probes</title>"));
        assert!(base_html.contains("rel=\"canonical\" href=\"https://beaconprobes.com/incidents\""));
        assert!(base_html.contains("name=\"robots\" content=\"index, follow"));
        assert!(base_html.contains("\"@type\":\"CollectionPage\""));
        assert!(base_html.contains("\"@type\":\"BreadcrumbList\""));
        assert!(base_html.contains("\"@type\":\"ItemList\""));

        let search_html = app.get("/incidents?q=CDN").await.assert_ok().text();
        assert!(!search_html.contains("rel=\"canonical\""));
        assert!(!search_html.contains("property=\"og:url\""));
        assert!(search_html.contains("name=\"robots\" content=\"noindex, follow\""));

        let ongoing_html = app
            .get("/incidents?status=ongoing")
            .await
            .assert_ok()
            .text();
        assert!(!ongoing_html.contains("rel=\"canonical\""));
        assert!(ongoing_html.contains("name=\"robots\" content=\"noindex, follow\""));
    }
}
