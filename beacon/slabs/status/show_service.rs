use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::{
    load_daily_uptime_series, load_or_build_snapshot, render_daily_uptime_strip,
};
use crate::discovered_slabs::_layout::{
    format_timestamp, load_brand, resolve_theme, shell_themed, status_badge, ShellNav,
};
use crate::discovered_slabs::_limits::ProbeType;

const PAST_INCIDENTS_PAGE_SIZE: i64 = 10;

pub fn slab() -> SlabDef {
    SlabDef::get("/services/{slug}", handle)
        .name("status.show_service")
        .summary("Public per-service 30-day uptime and incident history page")
        .public()
}

#[derive(Debug, Default, Deserialize)]
struct ServiceQuery {
    page: Option<i64>,
}

#[derive(Debug, sqlx::FromRow)]
struct ServiceRow {
    id: String,
    name: String,
    slug: String,
    url: String,
    probe_type: String,
    status: String,
    last_status_code: Option<i64>,
    last_latency_ms: Option<i64>,
    last_checked_at: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct ServiceIncidentRow {
    id: String,
    title: String,
    status: String,
    body_md: String,
    created_at: String,
    resolved_at: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(slug): Path<String>,
    SlabQuery(query): SlabQuery<ServiceQuery>,
) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.optional_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand(&ctx).await;

    let service: ServiceRow = sqlx::query_as(
        "SELECT id, name, slug, url, probe_type, status, last_status_code, last_latency_ms, last_checked_at \
         FROM monitors \
         WHERE slug = ? AND enabled = 1",
    )
    .bind(slug.trim())
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("Service not found."))?;

    let now_dt = ctx.clock.now();
    let today_iso = format_rfc3339(now_dt)
        .get(..10)
        .unwrap_or("1970-01-01")
        .to_string();
    let daily_uptimes = load_daily_uptime_series(ctx.db.reader(), &service.id, now_dt).await?;
    let snapshot = load_or_build_snapshot(&ctx).await?;
    let under_maintenance = snapshot
        .monitors
        .iter()
        .find(|m| m.id == service.id)
        .is_some_and(|m| m.under_maintenance);

    let active_incidents: Vec<ServiceIncidentRow> = sqlx::query_as(
        "SELECT id, title, status, body_md, created_at, resolved_at \
         FROM status_incidents \
         WHERE status != 'resolved' \
           AND (monitor_id = ? \
                OR EXISTS (SELECT 1 FROM incident_monitors im WHERE im.incident_id = status_incidents.id AND im.monitor_id = ?)) \
         ORDER BY updated_at DESC, id DESC \
         LIMIT 20",
    )
    .bind(&service.id)
    .bind(&service.id)
    .fetch_all(ctx.db.reader())
    .await?;

    let page_num = query.page.unwrap_or(1).max(1);
    let offset = (page_num - 1).saturating_mul(PAST_INCIDENTS_PAGE_SIZE);
    let mut past_incidents: Vec<ServiceIncidentRow> = sqlx::query_as(
        "SELECT id, title, status, body_md, created_at, resolved_at \
         FROM status_incidents \
         WHERE status = 'resolved' \
           AND (monitor_id = ? \
                OR EXISTS (SELECT 1 FROM incident_monitors im WHERE im.incident_id = status_incidents.id AND im.monitor_id = ?)) \
         ORDER BY created_at DESC, id DESC \
         LIMIT ? OFFSET ?",
    )
    .bind(&service.id)
    .bind(&service.id)
    .bind(PAST_INCIDENTS_PAGE_SIZE + 1)
    .bind(offset)
    .fetch_all(ctx.db.reader())
    .await?;

    let has_next = past_incidents.len() > usize::try_from(PAST_INCIDENTS_PAGE_SIZE).unwrap_or(10);
    if has_next {
        past_incidents.pop();
    }

    let probe_kind = ProbeType::parse(&service.probe_type);
    let effective_status = if under_maintenance {
        "maintenance"
    } else {
        service.status.as_str()
    };

    let body = maud! {
        div class="space-y-7" {
            nav aria-label="Breadcrumb" {
                ol class="bc-breadcrumb" {
                    li { a href=(crate::routes::status::show_status()) class="hover:text-foreground transition-colors" { "Status" } }
                    li aria-hidden="true" { "/" }
                    li aria-current="page" class="text-foreground font-medium truncate" { (service.name) }
                }
            }

            header class="flex flex-wrap items-start justify-between gap-4" {
                div class="space-y-1.5 min-w-0" {
                    div class="flex flex-wrap items-center gap-2.5" {
                        h1 class="text-2xl font-semibold tracking-[-0.025em] truncate" { (service.name) }
                        (status_badge(effective_status))
                        @if probe_kind != ProbeType::Http {
                            span class="badge-outline font-mono" { (probe_kind.badge_label()) }
                        }
                    }
                    p class="text-sm font-mono text-muted-foreground break-all" { (service.url) }
                    @if let Some(ref ts) = service.last_checked_at {
                        p class="text-xs text-muted-foreground" {
                            "Last checked " (format_timestamp(ts))
                            @if let Some(code) = service.last_status_code { " · " (probe_kind.code_prefix()) " " (code) }
                            @if let Some(ms) = service.last_latency_ms { " · " (ms) " ms" }
                        }
                    }
                }
                div class="flex flex-wrap items-center gap-2 shrink-0" {
                    @if probe_kind != ProbeType::Smtp {
                        a
                            href=(crate::routes::status::visit_monitor(&service.slug))
                            target="_blank"
                            rel="nofollow noopener noreferrer"
                            class="btn-outline btn-sm"
                        { "Visit" }
                    }
                    @if session.is_some() {
                        a href=(crate::routes::monitors::show_monitor(&service.id)) class="btn-outline btn-sm" {
                            "Inspect"
                        }
                    }
                }
            }

            section class="card" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "30-day uptime" }
                }
                section {
                    (render_daily_uptime_strip(&daily_uptimes, &today_iso))
                }
            }

            @if !active_incidents.is_empty() {
                section class="space-y-3" {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Active incidents" }
                    div class="bc-panel bc-service-list" {
                        @for inc in &active_incidents {
                            article class="bc-service-row bc-incident-row-ongoing space-y-2" data-incident-status=(inc.status) {
                                div class="flex items-start justify-between gap-3" {
                                    a href=(crate::routes::incidents::show_incident(&inc.id)) class="font-semibold text-foreground hover:underline break-words min-w-0 flex-1" {
                                        (inc.title)
                                    }
                                    (status_badge(&inc.status))
                                }
                                div class="flex flex-col sm:flex-row sm:items-end justify-between gap-3 sm:gap-4" {
                                    div class="space-y-1.5 min-w-0 flex-1" {
                                        p class="text-sm text-muted-foreground max-w-[65ch]" { (html::markdown_to_plain_text(&inc.body_md)) }
                                        p class="text-xs text-muted-foreground" {
                                            "Opened " (format_timestamp(&inc.created_at))
                                        }
                                    }
                                    div class="flex items-center justify-end w-full sm:w-auto shrink-0" {
                                        a href=(crate::routes::incidents::show_incident(&inc.id)) class="btn-outline btn-sm shrink-0" {
                                            "Timeline"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            section class="space-y-3" {
                h2 class="text-base font-semibold tracking-[-0.015em]" { "Past incidents" }
                @if past_incidents.is_empty() {
                    div class="bc-panel px-6 py-10 text-center text-sm text-muted-foreground" {
                        p { "No past incidents recorded for " (service.name) "." }
                    }
                } @else {
                    div class="bc-panel bc-service-list" {
                        @for inc in &past_incidents {
                            article class="bc-service-row space-y-2" {
                                div class="flex items-start justify-between gap-3" {
                                    a href=(crate::routes::incidents::show_incident(&inc.id)) class="font-semibold text-foreground hover:underline break-words min-w-0 flex-1" {
                                        (inc.title)
                                    }
                                    (status_badge(&inc.status))
                                }
                                div class="flex flex-col sm:flex-row sm:items-end justify-between gap-3 sm:gap-4" {
                                    div class="space-y-1.5 min-w-0 flex-1" {
                                        p class="text-sm text-muted-foreground max-w-[65ch] line-clamp-2" { (html::markdown_to_plain_text(&inc.body_md)) }
                                        p class="text-xs text-muted-foreground" {
                                            "Opened " (format_timestamp(&inc.created_at))
                                            @if let Some(ref res) = inc.resolved_at {
                                                " · Resolved " (format_timestamp(res))
                                            }
                                        }
                                    }
                                    div class="flex items-center justify-end w-full sm:w-auto shrink-0" {
                                        a href=(crate::routes::incidents::show_incident(&inc.id)) class="btn-outline btn-sm shrink-0" {
                                            "Timeline"
                                        }
                                    }
                                }
                            }
                        }
                    }
                    @if page_num > 1 || has_next {
                        nav aria-label="Incident history pagination" class="flex items-center justify-between gap-3 pt-1" {
                            @if page_num > 1 {
                                a href=(format!("{}?page={}", crate::routes::status::show_service(&service.slug), page_num - 1)) class="btn-outline btn-sm" {
                                    "Newer"
                                }
                            } @else {
                                span {}
                            }
                            @if has_next {
                                a href=(format!("{}?page={}", crate::routes::status::show_service(&service.slug), page_num + 1)) class="btn-outline btn-sm" {
                                    "Older"
                                }
                            }
                        }
                    }
                }
            }
        }
    };

    let page = shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(
            session.as_ref(),
            &crate::routes::status::show_service(&service.slug),
        )
        .section("Status"),
        theme,
        &service.name,
        flash.as_ref(),
        body,
    );
    Ok((jar, page))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;

    #[tokio::test]
    async fn renders_public_service_page_with_daily_uptime_and_incidents() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let mon_id = id::new("mon");
        let inc_id = id::new("inc");

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, position, status, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Checkout API', 'checkout-api', 'https://checkout.example.com', 10.0, 'up', 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO daily_uptimes (monitor_id, day, up_checks, total_checks, updated_at) \
             VALUES (?, ?, 99, 100, ?)",
        )
        .bind(&mon_id)
        .bind(&now[..10])
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents (id, monitor_id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at, resolved_at) \
             VALUES (?, ?, 'Checkout latency spike', 'checkout-spike', 'minor', 'resolved', 'Cleared stale cache.', 'fp_svc', 1, 'usr_1', ?, ?, ?)",
        )
        .bind(&inc_id)
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.get("/services/checkout-api")
            .await
            .assert_ok()
            .assert_contains("Checkout API")
            .assert_contains("99.00% uptime")
            .assert_contains("Checkout latency spike");

        app.get("/services/nonexistent").await.assert_not_found();
    }
}
