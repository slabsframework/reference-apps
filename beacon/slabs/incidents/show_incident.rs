use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

use super::_helpers::{next_update_select, upcoming_update};
use super::_suggestions::load_followup_suggestions;
use crate::discovered_slabs::_layout::{
    format_timestamp, icon_minus, icon_plus, load_brand, load_viewer, shell_with_seo, status_badge,
    ShellNav,
};
use crate::discovered_slabs::_limits::format_downtime_duration;
use crate::discovered_slabs::_seo::{build_incident_detail_seo, IncidentDetailSeoInput};

pub fn slab() -> SlabDef {
    SlabDef::get("/incidents/{incident_id}", handle)
        .name("incidents.show")
        .summary("Show an incident's append-only timeline and update composer")
        .public()
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
struct IncidentDetail {
    id: String,
    monitor_id: Option<String>,
    title: String,
    status: String,
    body_md: String,
    acknowledged_by: Option<String>,
    acknowledged_at: Option<String>,
    resolved_at: Option<String>,
    next_update_at: Option<String>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
struct TimelineEntry {
    id: String,
    status: String,
    body_md: String,
    author_name: String,
    created_at: String,
}

#[derive(Debug, Serialize)]
struct IncidentDetailPayload {
    incident: IncidentDetail,
    updates: Vec<TimelineEntry>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(incident_id): Path<String>,
) -> SlabResult<(CookieJar, HtmlOrJson<IncidentDetailPayload>)> {
    let session = ctx.auth.optional_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);

    let incident: IncidentDetail = sqlx::query_as(
        "SELECT id, monitor_id, title, status, body_md, acknowledged_by, \
                acknowledged_at, resolved_at, next_update_at, created_at, updated_at \
         FROM status_incidents \
         WHERE id = ?",
    )
    .bind(&incident_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("Incident not found."))?;

    let updates: Vec<TimelineEntry> = sqlx::query_as(
        "SELECT id, status, body_md, author_name, created_at \
         FROM incident_updates \
         WHERE incident_id = ? \
         ORDER BY created_at ASC, id ASC",
    )
    .bind(&incident.id)
    .fetch_all(ctx.db.reader())
    .await?;

    let mut affected_services: Vec<(String, String)> = sqlx::query_as(
        "SELECT m.name, m.slug \
         FROM incident_monitors im \
         JOIN monitors m ON m.id = im.monitor_id \
         WHERE im.incident_id = ? \
         ORDER BY m.position ASC, m.id ASC",
    )
    .bind(&incident.id)
    .fetch_all(ctx.db.reader())
    .await?;

    if affected_services.is_empty() {
        if let Some(mid) = incident.monitor_id.as_deref() {
            if let Some(pair) = sqlx::query_as::<_, (String, String)>(
                "SELECT name, slug FROM monitors WHERE id = ?",
            )
            .bind(mid)
            .fetch_optional(ctx.db.reader())
            .await?
            {
                affected_services.push(pair);
            }
        }
    }

    let affected_names: Vec<String> = affected_services
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let followup_suggestions = if session.is_some() {
        load_followup_suggestions(
            ctx.db.reader(),
            &incident.id,
            &affected_names,
            &incident.status,
        )
        .await?
    } else {
        Vec::new()
    };

    let brand = load_brand(&ctx).await;
    let viewer = load_viewer(&ctx, session.as_ref()).await;
    let seo = build_incident_detail_seo(
        &ctx,
        &headers,
        &IncidentDetailSeoInput {
            site_name: &brand.site_name,
            incident_id: &incident.id,
            title: &incident.title,
            body_md: &incident.body_md,
            created_at: &incident.created_at,
            updated_at: &incident.updated_at,
        },
    );

    let promised_update = upcoming_update(incident.next_update_at.as_deref(), &ctx);

    let downtime = incident
        .resolved_at
        .as_deref()
        .and_then(|res| format_downtime_duration(&incident.created_at, res));

    let payload = IncidentDetailPayload {
        incident: incident.clone(),
        updates: updates.clone(),
    };

    let response = HtmlOrJson::negotiate(
        &headers,
        || {
            let body = maud! {
                div class="space-y-7" {
                    nav aria-label="Breadcrumb" {
                        ol class="bc-breadcrumb" {
                            li { a href=(crate::routes::status::show_status()) class="hover:text-foreground transition-colors" { "Status" } }
                            li aria-hidden="true" { "/" }
                            li { a href=(crate::routes::incidents::list_incidents()) class="hover:text-foreground transition-colors" { "Incidents" } }
                            li aria-hidden="true" { "/" }
                            li aria-current="page" class="text-foreground font-medium truncate max-w-[14rem] sm:max-w-md" { (incident.title) }
                        }
                    }

                    header class="space-y-2" {
                        div class="flex flex-wrap items-center gap-2.5" {
                            (status_badge(&incident.status))
                            @for (svc_name, svc_slug) in &affected_services {
                                a href=(crate::routes::status::show_service(svc_slug)) class="badge-outline font-mono" {
                                    (svc_name)
                                }
                            }
                            @if let Some(ref dur) = downtime {
                                span class="text-xs text-muted-foreground" { "· Duration: " (dur) }
                            }
                        }
                        h1 { (incident.title) }
                        p class="text-muted-foreground" {
                            "Opened " (format_timestamp(&incident.created_at))
                            @if let Some(ref res) = incident.resolved_at {
                                " · Resolved " (format_timestamp(res))
                            }
                            @if let Some(next) = promised_update {
                                " · Next update by " (format_timestamp(next))
                            }
                        }
                    }

                    section aria-label="Incident timeline" class="space-y-4" {
                        ol class="bc-journal" {
                            @for entry in &updates {
                                li class="bc-journal-entry" data-status=(entry.status) {
                                    div class="flex flex-wrap items-center gap-2.5 text-xs text-muted-foreground" {
                                        (status_badge(&entry.status))
                                        span class="font-medium text-foreground" { (entry.author_name) }
                                        span aria-hidden="true" { "·" }
                                        (format_timestamp(&entry.created_at))
                                    }
                                    div class="prose text-sm text-foreground mt-2" {
                                        (html::render_markdown(&entry.body_md))
                                    }
                                }
                            }
                        }
                    }

                    @if session.is_some() {
                        @let update_form = maud! {
                            form
                                id="post-update-form"
                                method="post"
                                action=(crate::routes::incidents::post_update(&incident.id))
                                class="space-y-4"
                            {
                                div class="space-y-1.5" {
                                    label for="update-status" class="label" { "Status" }
                                    select id="update-status" name="status" class="select w-full sm:max-w-xs" {
                                        option value="down" selected[incident.status == "down"] { "Down" }
                                        option value="degraded" selected[incident.status == "degraded"] { "Degraded" }
                                        option value="resolved" selected[incident.status == "resolved"] { "Resolved" }
                                    }
                                }
                                div class="space-y-1.5" {
                                    label for="update-body" class="label" { "Update note" }
                                    textarea
                                        id="update-body"
                                        name="body_md"
                                        rows="3"
                                        required
                                        placeholder="Share what changed, what you found, or confirm everything is back up."
                                        class="textarea w-full"
                                    {}
                                    @if !followup_suggestions.is_empty() {
                                        div class="bc-suggestion-row" aria-label="Suggested updates" {
                                            @for suggestion in &followup_suggestions {
                                                button
                                                    type="button"
                                                    class="bc-suggestion-chip"
                                                    data-fill-target="update-body"
                                                    data-fill-value=(suggestion)
                                                { (suggestion) }
                                            }
                                        }
                                    }
                                }
                                div class="sm:max-w-xs" { (next_update_select("update-next")) }
                                button type="submit" class="btn-primary w-full sm:w-auto" { "Post update" }
                            }
                        };
                        @if incident.status == "resolved" {
                            details class="card bc-disclosure" {
                                summary class="cursor-pointer flex items-center gap-3.5" {
                                    span class="bc-disclosure-icon" aria-hidden="true" {
                                        (icon_plus("h-4 w-4 bc-disclosure-open"))
                                        (icon_minus("h-4 w-4 bc-disclosure-close"))
                                    }
                                    div class="space-y-0.5 min-w-0" {
                                        p class="text-base font-semibold text-foreground" { "Add a follow-up note" }
                                        p class="text-xs text-muted-foreground" { "Adds a timestamped entry below previous updates." }
                                    }
                                }
                                section { (update_form) }
                            }
                        } @else {
                            article class="card min-w-0" {
                                header {
                                    h2 { "Post an update" }
                                    p { "Adds a timestamped entry below previous updates." }
                                }
                                section { (update_form) }
                            }
                        }
                    }
                }
            };

            shell_with_seo(
                &ctx,
                &brand,
                &ShellNav::new(
                    session.as_ref(),
                    &crate::routes::incidents::show_incident(&incident.id),
                )
                .viewer(viewer.as_ref())
                .section("Incidents"),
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
    use slabs::prelude::id;

    #[tokio::test]
    async fn renders_append_only_timeline_entries_chronologically() {
        let app = crate::test_app().await;
        let inc_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'API slowdown', 'api-slowdown', 'minor', 'degraded', 'First note', 'fp_1', 1, 'usr_1', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO incident_updates (id, incident_id, status, body_md, author_name, created_by, created_at) \
             VALUES ('upd_1', ?, 'degraded', 'First note', 'Alex', 'usr_1', '2026-12-16T10:00:00Z'), \
                    ('upd_2', ?, 'resolved', 'Fixed cache miss', 'Sam', 'usr_2', '2026-12-16T10:08:00Z')",
        )
        .bind(&inc_id)
        .bind(&inc_id)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let html = app
            .get(&format!("/incidents/{inc_id}"))
            .await
            .assert_ok()
            .text();
        let first = html.find("First note").unwrap();
        let second = html.find("Fixed cache miss").unwrap();
        assert!(first < second);
    }
}
