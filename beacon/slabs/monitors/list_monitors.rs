use axum::extract::State;
use axum::http::HeaderMap;
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    load_brand, resolve_theme, shell_themed, status_accent_class, status_badge, Brand,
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

    let mut qb: QueryBuilder<'_, sqlx::Sqlite> = QueryBuilder::new(
        "SELECT id, name, slug, url, method, expected_status, interval_secs, \
                position, status, last_status_code, last_latency_ms, last_checked_at, \
                consecutive_failures, enabled, created_by, created_at, updated_at \
         FROM monitors",
    );

    let mut has_where = false;
    if let Some(enabled) = query.enabled {
        qb.push(" WHERE enabled = ");
        qb.push_bind(enabled);
        has_where = true;
    }
    if let Some((cursor_pos, cursor_id)) = cursor_parts {
        qb.push(if has_where { " AND " } else { " WHERE " });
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
    let brand = load_brand(&ctx).await;

    let response = HtmlOrJson::negotiate(
        &headers,
        || {
            render_page(
                &ctx,
                &brand,
                session.as_ref(),
                theme,
                flash.as_ref(),
                &query,
                &page,
            )
        },
        || page.clone(),
    );
    Ok((jar, response))
}

fn render_page(
    ctx: &AppCtx,
    brand: &Brand,
    session: Option<&Session>,
    theme: Theme,
    flash: Option<&Flash>,
    query: &ListQuery,
    page: &CursorPage<MonitorRow>,
) -> Markup {
    let is_admin = session.is_some_and(|s| s.role == "admin");
    let next_href = page.next_cursor.as_ref().map(|cur| match query.enabled {
        Some(en) => format!(
            "{}?enabled={en}&cursor={cur}",
            crate::routes::monitors::list_monitors()
        ),
        None => format!("{}?cursor={cur}", crate::routes::monitors::list_monitors()),
    });

    let body = maud! {
        div class="flex flex-wrap items-center justify-between gap-4" {
            div {
                h1 class="text-2xl font-semibold tracking-tight" { "Monitors" }
                p class="text-sm text-muted-foreground mt-1" {
                    "HTTP endpoints and heartbeat targets monitored by Beacon."
                }
            }
            div class="flex flex-wrap items-center gap-1.5 text-sm" {
                a href=(crate::routes::monitors::list_monitors())
                    class=(if query.enabled.is_none() { "badge" } else { "badge-outline hover:bg-accent" }) { "All" }
                a href=(format!("{}?enabled=1", crate::routes::monitors::list_monitors()))
                    class=(if query.enabled == Some(1) { "badge" } else { "badge-outline hover:bg-accent" }) { "Enabled" }
                a href=(format!("{}?enabled=0", crate::routes::monitors::list_monitors()))
                    class=(if query.enabled == Some(0) { "badge" } else { "badge-outline hover:bg-accent" }) { "Paused" }
            }
        }

        details class="card accent-blue" open[page.items.is_empty()] {
            summary class="cursor-pointer list-none flex flex-wrap items-center justify-between gap-2 px-6 py-4 font-semibold" {
                div class="space-y-0.5" {
                    span class="text-base font-semibold" { "+ Add monitor" }
                    p class="text-xs font-normal text-muted-foreground" { "Configure a new HTTP probe with an optional encrypted authorization header." }
                }
                span class="badge-outline text-xs" { "Toggle form" }
            }
            section class="space-y-4 pt-0" {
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
                        label for="interval_secs" class="label" { "Check interval (seconds)" }
                        input id="interval_secs" name="interval_secs" type="number" inputmode="numeric" value="60" min="15" max="86400" class="input w-full";
                    }
                    div class="space-y-1.5" {
                        label for="auth_header" class="label" { "Authorization header (optional)" }
                        input id="auth_header" name="auth_header" type="password" autocomplete="new-password" spellcheck="false" placeholder="Bearer …" class="input w-full";
                    }
                    div class="sm:col-span-2 flex justify-end" {
                        button type="submit" class="btn" { "Create monitor" }
                    }
                }
            }
        }

        section class="space-y-3" {
            @if page.items.is_empty() {
                div class="card accent-slate" {
                    section class="text-center py-8 space-y-1.5" {
                        p class="font-medium text-sm" { "No monitors yet" }
                        p class="text-sm text-muted-foreground" {
                            "Add your first HTTP endpoint above to begin 60-second uptime checks and status page reporting."
                        }
                    }
                }
            } @else {
                div class="grid grid-cols-1 gap-3" {
                    @for m in &page.items {
                        @let row_cls = format!("card beacon-card {}", status_accent_class(&m.status));
                        article id=(format!("monitor-row-{}", m.id)) class=(row_cls) {
                            section class="flex flex-wrap items-center justify-between gap-4" {
                                div class="min-w-0 space-y-1.5" {
                                    div class="flex flex-wrap items-center gap-2" {
                                        a href=(crate::routes::monitors::show_monitor(&m.id)) class="font-semibold hover:underline" {
                                            (m.name)
                                        }
                                        (status_badge(&m.status))
                                        @if m.enabled == 0 {
                                            span class="status-pill pill-pending" { "Paused" }
                                        }
                                    }
                                    p class="text-xs text-muted-foreground font-mono break-all" {
                                        (m.method) " " (m.url)
                                    }
                                    div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground" {
                                        @if let Some(ms) = m.last_latency_ms {
                                            span class="badge-outline font-mono" { (ms) " ms" }
                                        }
                                        @if let Some(code) = m.last_status_code {
                                            span class="badge-outline font-mono" { "HTTP " (code) }
                                        }
                                        span class="badge-outline font-mono" { "Every " (m.interval_secs) "s" }
                                        a href=(crate::routes::status::visit_monitor(&m.slug)) class="badge-outline hover:bg-accent" { "Visit ↗" }
                                    }
                                }
                                div class="flex flex-wrap items-center gap-2" {
                                    a href=(crate::routes::monitors::show_monitor(&m.id)) class="btn-outline btn-sm" { "Inspect →" }
                                    @if is_admin {
                                        button type="button"
                                            class="btn-destructive btn-sm"
                                            hx-delete=(crate::routes::monitors::delete_monitor(&m.id))
                                            hx-confirm=(format!("Delete monitor {}?", m.name))
                                        { "Delete" }
                                    }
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
    };

    shell_themed(ctx, brand, session, theme, "Monitors", flash, body)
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

        let read_token = app.acting_as_bearer("usr_1", "member", "read").await;
        let json_res = app.get_with_bearer("/monitors", &read_token).await;
        json_res.assert_ok();
        let page: CursorPage<MonitorRow> = json_res.json();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].name, "Core API");
        assert!(!page.has_more);

        let cookie = app.acting_as("usr_1", "member").await;
        app.get_with_cookie("/monitors", &cookie)
            .await
            .assert_ok()
            .assert_contains("<!DOCTYPE html>")
            .assert_contains("Core API")
            .assert_contains("monitor-form-errors");
    }

    #[tokio::test]
    async fn cursor_pagination_and_enabled_filter_work() {
        let app = crate::test_app().await;
        seed_monitor(&app, "First", "first", 1.0, 1).await;
        seed_monitor(&app, "Second", "second", 2.0, 1).await;
        seed_monitor(&app, "Third", "third", 3.0, 1).await;
        seed_monitor(&app, "Paused", "paused", 4.0, 0).await;

        let token = app.acting_as_bearer("usr_1", "member", "read").await;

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
}
