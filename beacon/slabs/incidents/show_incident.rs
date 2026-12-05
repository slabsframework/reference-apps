use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use std::time::Duration;

use crate::discovered_slabs::_layout::{
    format_timestamp, load_brand, resolve_theme, severity_badge, shell_themed, status_badge,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/incidents/{incident_id}", handle)
        .name("incidents.show")
        .summary("Show incident report, sanitized markdown body, presence, and responder controls")
        .public()
}

#[derive(Debug, sqlx::FromRow)]
struct IncidentDetail {
    id: String,
    monitor_id: Option<String>,
    title: String,
    severity: String,
    status: String,
    body_md: String,
    version: i64,
    acknowledged_by: Option<String>,
    acknowledged_at: Option<String>,
    resolved_at: Option<String>,
    created_at: String,
    updated_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(incident_id): Path<String>,
) -> SlabResult<(CookieJar, Markup)> {
    let inc: IncidentDetail = sqlx::query_as(
        "SELECT id, monitor_id, title, severity, status, body_md, version, \
                acknowledged_by, acknowledged_at, resolved_at, created_at, updated_at \
         FROM status_incidents \
         WHERE id = ?",
    )
    .bind(&incident_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("incident not found"))?;

    let rendered_body = slabs::html::render_markdown(&inc.body_md);
    let responders = ctx.realtime.list_presence(&format!("incident:{}", inc.id));

    let session = ctx.auth.optional_session(&jar).await?;
    let ack_url = if session.is_some() {
        Some(ctx.auth.sign_url(
            &crate::routes::incidents::acknowledge_incident(&inc.id),
            Duration::from_secs(86_400),
        )?)
    } else {
        None
    };

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand(&ctx).await;
    let ws_endpoint = crate::routes::realtime::incident_ws(&inc.id);

    let body = maud! {
        div class="space-y-2" {
            div class="flex flex-wrap items-center gap-2 text-sm text-muted-foreground" {
                a href=(crate::routes::incidents::list_incidents()) class="hover:text-foreground" { "Incidents" }
                span { "/" }
                span class="font-mono text-xs" { (inc.id) }
            }
            div class="flex flex-wrap items-center justify-between gap-3" {
                div class="flex flex-wrap items-center gap-2.5 min-w-0" {
                    h1 class="text-2xl font-semibold tracking-[-0.025em] break-words" { (inc.title) }
                    (status_badge(&inc.status))
                    (severity_badge(&inc.severity))
                }
                @if let Some(ref link) = ack_url {
                    a href=(link) class="btn-outline btn-sm" { "Acknowledge incident" }
                }
            }
            p class="text-xs text-muted-foreground" {
                "Opened " (format_timestamp(&inc.created_at))
                " · Updated " (format_timestamp(&inc.updated_at))
                @if let Some(ref ack_at) = inc.acknowledged_at {
                    " · Acknowledged " (format_timestamp(ack_at))
                    @if let Some(ref ack_by) = inc.acknowledged_by {
                        " by " (ack_by)
                    }
                }
                @if let Some(ref res_at) = inc.resolved_at {
                    " · Resolved " (format_timestamp(res_at))
                }
            }
            @if let Some(ref mid) = inc.monitor_id {
                p class="text-xs text-muted-foreground" {
                    "Linked monitor: "
                    a href=(crate::routes::monitors::show_monitor(mid)) class="font-mono hover:underline" { (mid) }
                }
            }
        }

        article class="card" {
            header {
                h2 class="text-base font-semibold tracking-[-0.015em]" { "Incident report" }
            }
            section class="prose prose-sm max-w-none space-y-3" {
                (rendered_body)
            }
        }

        section class="card"
            data-incident-warroom=[session.as_ref().map(|_| "")]
            data-ws-url=[session.as_ref().map(|_| ws_endpoint.as_str())]
        {
            header class="flex flex-wrap items-start justify-between gap-3" {
                div class="space-y-0.5" {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Active responders" }
                    p { "Operators viewing this incident over WebSockets." }
                }
                @if session.is_some() {
                    span class="status-pill pill-pending" data-warroom-status="" {
                        span class="beacon-dot beacon-dot-pending" data-warroom-dot="" aria-hidden="true" {}
                        span data-warroom-status-label="" { "Connecting…" }
                    }
                }
            }
            section class="space-y-4 text-sm" {
                div data-warroom-responders="" {
                    @if responders.is_empty() {
                        p class="text-muted-foreground" { "No responders currently connected." }
                    } @else {
                        ul class="flex flex-wrap gap-2" {
                            @for entry in &responders {
                                @let display = entry
                                    .meta
                                    .get("name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(&entry.key);
                                li class="status-pill pill-up" {
                                    span class="beacon-dot beacon-dot-up" aria-hidden="true" {}
                                    span { (display) }
                                }
                            }
                        }
                    }
                }
                @if session.is_some() {
                    div class="space-y-2.5 pt-3 border-t border-border" {
                        div class="bc-warroom-notes empty:hidden" data-warroom-notes="" role="log" aria-live="polite" aria-label="Live responder notes" {}
                        form class="flex flex-col sm:flex-row gap-2" data-warroom-form="" {
                            label for="warroom-note-input" class="sr-only" { "Send a live responder note" }
                            input
                                id="warroom-note-input"
                                type="text"
                                name="note"
                                maxlength="500"
                                autocomplete="off"
                                placeholder="Post a live war-room note to active responders…"
                                class="input flex-1 min-w-0"
                                data-warroom-input="";
                            button type="submit" class="btn-outline btn-sm" data-warroom-send="" { "Send note" }
                        }
                        div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground" {
                            span { "WebSocket" }
                            code class="rounded bg-muted px-2 py-0.5 font-mono break-all" translate="no" {
                                (ws_endpoint)
                            }
                        }
                    }
                }
            }
        }

        @if session.is_some() {
            section class="card" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Post an update" }
                    p { "Uses optimistic locking at version " (inc.version) "." }
                }
                section {
                    form method="post" action=(crate::routes::incidents::update_incident(&inc.id)) class="space-y-4" {
                        input type="hidden" name="version" value=(inc.version);
                        div class="grid grid-cols-1 sm:grid-cols-2 gap-4" {
                            div class="space-y-1.5" {
                                label for="status" class="label" { "Status" }
                                select id="status" name="status" class="select w-full" {
                                    option value="investigating" selected[inc.status == "investigating"] { "Investigating" }
                                    option value="identified" selected[inc.status == "identified"] { "Identified" }
                                    option value="monitoring" selected[inc.status == "monitoring"] { "Monitoring" }
                                    option value="resolved" selected[inc.status == "resolved"] { "Resolved" }
                                }
                            }
                            div class="space-y-1.5" {
                                label for="severity" class="label" { "Severity" }
                                select id="severity" name="severity" class="select w-full" {
                                    option value="minor" selected[inc.severity == "minor"] { "Minor" }
                                    option value="major" selected[inc.severity == "major"] { "Major" }
                                    option value="critical" selected[inc.severity == "critical"] { "Critical" }
                                }
                            }
                        }
                        div class="space-y-1.5" {
                            label for="body_md" class="label" { "Update body in Markdown" }
                            textarea id="body_md" name="body_md" rows="5" required class="textarea w-full" { (inc.body_md) }
                        }
                        div class="flex justify-end" {
                            button type="submit" class="btn" { "Save update" }
                        }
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
            session.as_ref(),
            theme,
            &inc.title,
            flash.as_ref(),
            body,
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_incident(app: &slabs::test::TestApp, body_md: &str) -> String {
        let inc_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();
        let fp = fingerprint(&["incident", "global", "outage"]);
        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, \
             fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'API Outage', 'api-outage', 'critical', 'investigating', ?, ?, 1, 'usr_1', ?, ?)",
        )
        .bind(&inc_id)
        .bind(body_md)
        .bind(&fp)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        inc_id
    }

    #[tokio::test]
    async fn renders_sanitized_markdown_and_authenticated_controls() {
        let app = crate::test_app().await;
        let inc_id = seed_incident(
            &app,
            "**Root cause** found.\n\n<script>alert('xss')</script>\n\nSafe text.",
        )
        .await;

        let public_resp = app.get(&format!("/incidents/{inc_id}")).await;
        public_resp
            .assert_ok()
            .assert_contains("<strong>Root cause</strong>")
            .assert_contains("Safe text.");
        assert!(!public_resp.text().contains("<script>alert"));
        assert!(!public_resp.text().contains("name=\"version\""));

        let cookie = app.acting_as("usr_1", "member").await;
        let auth_resp = app
            .get_with_cookie(&format!("/incidents/{inc_id}"), &cookie)
            .await;
        auth_resp
            .assert_ok()
            .assert_contains("name=\"version\"")
            .assert_contains("value=\"1\"")
            .assert_contains(&format!("/incidents/{inc_id}/ack?"))
            .assert_contains(&format!("/ws/incidents/{inc_id}"));
    }

    #[tokio::test]
    async fn unknown_incident_returns_404() {
        let app = crate::test_app().await;
        app.get("/incidents/inc_missing").await.assert_not_found();
    }
}
