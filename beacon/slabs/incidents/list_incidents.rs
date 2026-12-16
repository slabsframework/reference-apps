use axum::extract::State;
use axum::http::{HeaderMap, Method};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    format_timestamp, icon_minus, icon_plus, load_brand, resolve_theme, shell_themed_with_seo,
    status_badge, ShellNav,
};
use crate::discovered_slabs::_seo::build_incidents_seo;

pub fn slab() -> SlabDef {
    SlabDef::get("/incidents", handle)
        .name("incidents.list")
        .summary("List open and resolved incidents and scheduled maintenance windows")
        .public()
}

#[derive(Debug, Default, Deserialize)]
struct IncidentListQuery {
    status: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
struct IncidentRow {
    id: String,
    monitor_id: Option<String>,
    title: String,
    status: String,
    body_md: String,
    created_at: String,
    resolved_at: Option<String>,
    updated_at: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
struct MaintenanceRow {
    id: String,
    title: String,
    body_md: String,
    starts_at: String,
    ends_at: String,
    status: String,
}

#[derive(Debug, Serialize)]
struct IncidentsPayload {
    incidents: Vec<IncidentRow>,
    maintenances: Vec<MaintenanceRow>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    SlabQuery(query): SlabQuery<IncidentListQuery>,
) -> SlabResult<(CookieJar, HtmlOrJson<IncidentsPayload>)> {
    let session = ctx.auth.optional_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let ongoing_only = query
        .status
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("ongoing"));

    let incidents: Vec<IncidentRow> = if ongoing_only {
        sqlx::query_as(
            "SELECT id, monitor_id, title, status, body_md, created_at, resolved_at, updated_at \
             FROM status_incidents \
             WHERE status != 'resolved' \
             ORDER BY updated_at DESC, id DESC \
             LIMIT 100",
        )
        .fetch_all(ctx.db.reader())
        .await?
    } else {
        sqlx::query_as(
            "SELECT id, monitor_id, title, status, body_md, created_at, resolved_at, updated_at \
             FROM status_incidents \
             ORDER BY updated_at DESC, id DESC \
             LIMIT 100",
        )
        .fetch_all(ctx.db.reader())
        .await?
    };

    let (ongoing_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM status_incidents WHERE status != 'resolved'")
            .fetch_one(ctx.db.reader())
            .await?;

    let maintenances: Vec<MaintenanceRow> = sqlx::query_as(
        "SELECT id, title, body_md, starts_at, ends_at, status \
         FROM maintenances \
         WHERE status IN ('scheduled', 'in_progress') \
         ORDER BY starts_at ASC, id ASC \
         LIMIT 20",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let monitors: Vec<(String, String)> = if session.is_some() {
        sqlx::query_as("SELECT id, name FROM monitors ORDER BY position ASC, id ASC")
            .fetch_all(ctx.db.reader())
            .await?
    } else {
        Vec::new()
    };

    let brand = load_brand(&ctx).await;
    let theme = resolve_theme(&ctx, &jar);
    let seo = build_incidents_seo(&ctx, &headers, &brand.site_name, ongoing_only);

    let payload = IncidentsPayload {
        incidents: incidents.clone(),
        maintenances: maintenances.clone(),
    };

    let response = HtmlOrJson::negotiate(
        &headers,
        || {
            let body = maud! {
                div class="space-y-7" {
                    header class="flex flex-wrap items-end justify-between gap-4" {
                        div class="space-y-1" {
                            h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Incidents" }
                            p class="text-sm text-muted-foreground" {
                                "Outages and planned maintenance for " (brand.site_name) "."
                            }
                        }
                        nav class="bc-filter-group" aria-label="Filter incidents" {
                            a
                                href=(crate::routes::incidents::list_incidents())
                                class=(if !ongoing_only { "bc-filter-tab bc-filter-tab-active" } else { "bc-filter-tab" })
                                aria-current=[(!ongoing_only).then_some("page")]
                            { "All" }
                            a
                                href=(format!("{}?status=ongoing", crate::routes::incidents::list_incidents()))
                                class=(if ongoing_only { "bc-filter-tab bc-filter-tab-active" } else { "bc-filter-tab" })
                                aria-current=[ongoing_only.then_some("page")]
                            {
                                "Ongoing"
                                @if ongoing_count > 0 {
                                    span class="bc-filter-count" { (ongoing_count) }
                                }
                            }
                        }
                    }

                    @if let Some(ref ses) = session {
                        div class="grid gap-4 md:grid-cols-2" {
                            details class="card bc-disclosure" {
                                summary class="cursor-pointer flex items-center gap-3.5" {
                                    span class="bc-disclosure-icon" aria-hidden="true" {
                                        (icon_plus("h-4 w-4 bc-disclosure-open"))
                                        (icon_minus("h-4 w-4 bc-disclosure-close"))
                                    }
                                    div class="space-y-0.5 min-w-0" {
                                        p class="text-base font-semibold text-foreground" { "Post an incident" }
                                        p class="text-xs text-muted-foreground" { "Tell customers what is affected and what you are doing." }
                                    }
                                }
                                section {
                                    form
                                        method="post"
                                        action=(crate::routes::incidents::create_incident())
                                        class="space-y-4"
                                    {
                                        div class="space-y-1.5" {
                                            label for="inc-title" class="label" { "Title" }
                                            input id="inc-title" name="title" type="text" required placeholder="Slow responses on checkout" class="input w-full";
                                        }
                                        div class="grid gap-4 sm:grid-cols-2" {
                                            div class="space-y-1.5" {
                                                label for="inc-status" class="label" { "Status" }
                                                select id="inc-status" name="status" class="select w-full" {
                                                    option value="down" selected { "Down" }
                                                    option value="degraded" { "Degraded" }
                                                }
                                            }
                                            @if !monitors.is_empty() {
                                                div class="space-y-1.5" {
                                                    label for="inc-monitor" class="label" { "Affected service" }
                                                    select id="inc-monitor" name="monitor_id" class="select w-full" {
                                                        option value="" { "None specified" }
                                                        @for (mid, mname) in &monitors {
                                                            option value=(mid) { (mname) }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        div class="space-y-1.5" {
                                            label for="inc-body" class="label" { "Update" }
                                            textarea id="inc-body" name="body_md" rows="3" required placeholder="Investigating slow responses on checkout. Next update in 15 minutes." class="textarea w-full" {}
                                        }
                                        button type="submit" class="btn-primary w-full sm:w-auto" { "Post incident" }
                                    }
                                }
                            }

                            details class="card bc-disclosure" {
                                summary class="cursor-pointer flex items-center gap-3.5" {
                                    span class="bc-disclosure-icon" aria-hidden="true" {
                                        (icon_plus("h-4 w-4 bc-disclosure-open"))
                                        (icon_minus("h-4 w-4 bc-disclosure-close"))
                                    }
                                    div class="space-y-0.5 min-w-0" {
                                        p class="text-base font-semibold text-foreground" { "Schedule maintenance" }
                                        p class="text-xs text-muted-foreground" { "Announce planned work and pause automated outage alerts while it runs." }
                                    }
                                }
                                section {
                                    form
                                        method="post"
                                        action=(crate::routes::maintenance::create_maintenance())
                                        class="space-y-4"
                                    {
                                        div class="space-y-1.5" {
                                            label for="maint-title" class="label" { "Title" }
                                            input id="maint-title" name="title" type="text" required placeholder="Database upgrade" class="input w-full";
                                        }
                                        div class="space-y-1.5" {
                                            label for="maint-note" class="label" { "What to expect" }
                                            textarea id="maint-note" name="body_md" rows="2" placeholder="Brief read-only pause for about 5 minutes." class="textarea w-full" {}
                                        }
                                        div class="grid gap-4 sm:grid-cols-2" {
                                            div class="space-y-1.5" {
                                                label for="maint-when" class="label" { "When" }
                                                select id="maint-when" name="start_mode" class="select w-full" {
                                                    option value="now" selected { "Start right now" }
                                                    option value="in_15m" { "In 15 minutes" }
                                                    option value="in_1h" { "In 1 hour" }
                                                    option value="in_24h" { "In 24 hours" }
                                                }
                                            }
                                            div class="space-y-1.5" {
                                                label for="maint-duration" class="label" { "Expected duration" }
                                                select id="maint-duration" name="duration_minutes" class="select w-full" {
                                                    option value="15" { "15 minutes" }
                                                    option value="30" selected { "30 minutes" }
                                                    option value="60" { "1 hour" }
                                                    option value="120" { "2 hours" }
                                                }
                                            }
                                        }
                                        button type="submit" class="btn-outline w-full sm:w-auto" { "Save maintenance" }
                                    }
                                }
                            }
                        }

                        @if !maintenances.is_empty() {
                            section class="space-y-3" {
                                h2 class="text-base font-semibold tracking-[-0.015em]" { "Active and upcoming maintenance" }
                                div class="bc-panel bc-service-list" {
                                    @for m in &maintenances {
                                        @let del_url = crate::routes::maintenance::delete_maintenance(&m.id);
                                        @let del_headers = htmx::action_token_headers(&ctx.auth, &ses.id, &Method::DELETE, &del_url);
                                        article id=(format!("maintenance-row-{}", m.id)) class="bc-service-row flex flex-wrap items-start justify-between gap-4" {
                                            div class="space-y-1 min-w-0 flex-1" {
                                                div class="flex flex-wrap items-center gap-2" {
                                                    span class="font-semibold text-foreground" { (m.title) }
                                                    span class="status-pill pill-info" {
                                                        @if m.status == "in_progress" { "In progress" } @else { "Scheduled" }
                                                    }
                                                }
                                                @if !m.body_md.trim().is_empty() {
                                                    p class="text-sm text-muted-foreground" { (m.body_md) }
                                                }
                                                p class="text-xs text-muted-foreground" {
                                                    (format_timestamp(&m.starts_at)) " to " (format_timestamp(&m.ends_at))
                                                }
                                            }
                                            div class="flex flex-wrap items-center gap-2 shrink-0" {
                                                @if m.status == "scheduled" {
                                                    form method="post" action=(crate::routes::maintenance::update_maintenance(&m.id)) class="m-0" {
                                                        input type="hidden" name="status" value="in_progress";
                                                        button type="submit" class="btn-outline btn-sm" { "Start now" }
                                                    }
                                                }
                                                form method="post" action=(crate::routes::maintenance::update_maintenance(&m.id)) class="m-0" {
                                                    input type="hidden" name="status" value="completed";
                                                    button type="submit" class="btn-outline btn-sm" { "Mark done" }
                                                }
                                                button
                                                    type="button"
                                                    class="btn-outline btn-sm text-destructive"
                                                    hx-delete=(del_url)
                                                    hx-headers=(del_headers)
                                                    hx-swap="none"
                                                { "Cancel" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    section class="space-y-3" {
                        @if incidents.is_empty() {
                            div class="bc-panel px-6 py-10 text-center space-y-1 text-sm text-muted-foreground" {
                                p class="font-medium text-foreground" {
                                    @if ongoing_only { "No ongoing incidents" } @else { "No incidents recorded" }
                                }
                                p { "All monitored services are up." }
                            }
                        } @else {
                            div class="bc-panel bc-service-list" {
                                @for inc in &incidents {
                                    article class="bc-service-row flex flex-wrap items-start justify-between gap-4" {
                                        div class="space-y-1.5 min-w-0 flex-1" {
                                            div class="flex flex-wrap items-center gap-2.5" {
                                                a href=(crate::routes::incidents::show_incident(&inc.id)) class="font-semibold text-foreground hover:underline break-words" {
                                                    (inc.title)
                                                }
                                                (status_badge(&inc.status))
                                            }
                                            p class="text-sm text-muted-foreground line-clamp-2 max-w-[65ch]" {
                                                (inc.body_md)
                                            }
                                            p class="text-xs text-muted-foreground" {
                                                "Opened " (format_timestamp(&inc.created_at))
                                                @if let Some(ref res) = inc.resolved_at {
                                                    " · Resolved " (format_timestamp(res))
                                                }
                                            }
                                        }
                                        a href=(crate::routes::incidents::show_incident(&inc.id)) class="btn-outline btn-sm shrink-0" {
                                            "Timeline"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            };

            shell_themed_with_seo(
                &ctx,
                &brand,
                &ShellNav::new(session.as_ref(), crate::routes::incidents::list_incidents())
                    .section("Incidents"),
                theme,
                &seo,
                flash.as_ref(),
                body,
            )
        },
        || payload,
    );

    Ok((jar, response))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn lists_incidents_publicly_and_shows_composer_when_signed_in() {
        let app = crate::test_app().await;
        app.get("/incidents")
            .await
            .assert_ok()
            .assert_contains("No incidents recorded");

        let cookie = app.acting_as("usr_1", "member").await;
        app.get_with_cookie("/incidents", &cookie)
            .await
            .assert_ok()
            .assert_contains("Post an incident")
            .assert_contains("Schedule maintenance");
    }
}
