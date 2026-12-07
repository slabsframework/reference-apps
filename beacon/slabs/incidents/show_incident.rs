use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use std::time::Duration;

use crate::discovered_slabs::_layout::{
    format_timestamp, icon_check, load_brand, load_brand_for_org, resolve_theme, severity_badge,
    shell_themed, status_badge, ShellNav,
};
use crate::discovered_slabs::_organizations::{
    load_optional_organization, DEFAULT_ORGANIZATION_ID,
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
    monitor_name: Option<String>,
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

fn open_external_links_in_new_tab(mut markup: Markup) -> Markup {
    const PREFIX: &str = "<a href=\"";
    let mut out = String::with_capacity(markup.0.len());
    let mut rest = markup.0.as_str();

    while let Some((before, url_part)) = rest.split_once(PREFIX) {
        out.push_str(before);
        let bytes = url_part.as_bytes();
        let is_external = bytes
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"https://"))
            || bytes
                .get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"http://"));
        if is_external {
            out.push_str("<a target=\"_blank\" href=\"");
        } else {
            out.push_str(PREFIX);
        }
        rest = url_part;
    }

    out.push_str(rest);
    markup.0 = out;
    markup
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(incident_id): Path<String>,
) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.optional_session(&jar).await?;
    let current_org = load_optional_organization(&ctx, &jar, session.as_ref()).await;
    let scoped_org_id = match (session.is_some(), current_org.as_ref()) {
        (true, Some(org)) => org.id.as_str(),
        (true, None) => return Err(SlabError::not_found("incident not found")),
        (false, _) => DEFAULT_ORGANIZATION_ID,
    };

    let inc: IncidentDetail = sqlx::query_as(
        "SELECT i.id, i.monitor_id, m.name AS monitor_name, i.title, i.severity, i.status, \
                i.body_md, i.version, i.acknowledged_by, i.acknowledged_at, i.resolved_at, \
                i.created_at, i.updated_at \
         FROM status_incidents i \
         LEFT JOIN monitors m ON m.id = i.monitor_id \
         WHERE i.id = ? AND i.organization_id = ?",
    )
    .bind(&incident_id)
    .bind(scoped_org_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("incident not found"))?;

    let rendered_body = open_external_links_in_new_tab(slabs::html::render_markdown(&inc.body_md));
    let responders = ctx.realtime.list_presence(&format!("incident:{}", inc.id));

    let ack_url = if session.is_some() && inc.acknowledged_at.is_none() {
        Some(ctx.auth.sign_url(
            &crate::routes::incidents::acknowledge_incident(&inc.id),
            Duration::from_secs(86_400),
        )?)
    } else {
        None
    };

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = match current_org.as_ref() {
        Some(org) => load_brand_for_org(&ctx, org).await,
        None => load_brand(&ctx).await,
    };
    let ws_endpoint = crate::routes::realtime::incident_ws(&inc.id);

    let show_updated_step = inc.updated_at != inc.created_at
        && inc.acknowledged_at.as_deref() != Some(inc.updated_at.as_str())
        && inc.resolved_at.as_deref() != Some(inc.updated_at.as_str());

    let body = maud! {
        div class="space-y-4" {
            div class="space-y-2" {
                div class="flex flex-wrap items-center gap-2 text-sm text-muted-foreground" {
                    a href=(crate::routes::incidents::list_incidents()) class="hover:text-foreground" { "Incidents" }
                    span { "/" }
                    span class="font-mono text-xs" { (inc.id) }
                }
                div class="flex flex-wrap items-center justify-between gap-3" {
                    div class="flex flex-wrap items-center gap-2.5 min-w-0" {
                        h1 class="text-2xl font-semibold tracking-[-0.025em] break-words" { (inc.title) }
                        @if inc.status != "resolved" {
                            (status_badge(&inc.status))
                        }
                        (severity_badge(&inc.severity))
                    }
                    @if let Some(ref link) = ack_url {
                        a href=(link) class="btn-outline btn-sm" { "Acknowledge incident" }
                    }
                }
            }

            section class="bc-timeline-card" aria-label="Incident timeline" {
                ol class="bc-timeline" {
                    li class="bc-timeline-step" {
                        div class="bc-timeline-track" aria-hidden="true" {
                            span class="bc-timeline-node bc-timeline-node-opened" {
                                span class="bc-timeline-node-dot" {}
                            }
                        }
                        div class="bc-timeline-content" {
                            span class="bc-timeline-label" { "Opened" }
                            span class="bc-timeline-time" { (format_timestamp(&inc.created_at)) }
                        }
                    }

                    @if let Some(ref ack_at) = inc.acknowledged_at {
                        li class="bc-timeline-step" {
                            div class="bc-timeline-track" aria-hidden="true" {
                                span class="bc-timeline-node bc-timeline-node-ack" {
                                    span class="bc-timeline-node-dot" {}
                                }
                            }
                            div class="bc-timeline-content" {
                                span class="bc-timeline-label" { "Acknowledged" }
                                span class="bc-timeline-time" { (format_timestamp(ack_at)) }
                                @if let Some(ref ack_by) = inc.acknowledged_by {
                                    span class="bc-timeline-meta" { "by " (ack_by) }
                                }
                            }
                        }
                    }

                    @if show_updated_step {
                        li class="bc-timeline-step" {
                            div class="bc-timeline-track" aria-hidden="true" {
                                span class="bc-timeline-node bc-timeline-node-updated" {
                                    span class="bc-timeline-node-dot" {}
                                }
                            }
                            div class="bc-timeline-content" {
                                span class="bc-timeline-label" { "Updated" }
                                span class="bc-timeline-time" { (format_timestamp(&inc.updated_at)) }
                            }
                        }
                    }

                    @if let Some(ref res_at) = inc.resolved_at {
                        li class="bc-timeline-step" {
                            div class="bc-timeline-track" aria-hidden="true" {
                                span class="bc-timeline-node bc-timeline-node-resolved" {
                                    (icon_check("h-3 w-3"))
                                }
                            }
                            div class="bc-timeline-content" {
                                span class="bc-timeline-label" { "Resolved" }
                                span class="bc-timeline-time" { (format_timestamp(res_at)) }
                            }
                        }
                    }
                }

                @if let Some(ref mid) = inc.monitor_id {
                    div class="bc-timeline-footer" {
                        span class="font-medium text-foreground/80" { "Affected service" }
                        @if session.is_some() {
                            a
                                href=(crate::routes::monitors::show_monitor(mid))
                                class="inline-flex items-center gap-2 font-medium text-foreground hover:underline"
                            {
                                span { (inc.monitor_name.as_deref().unwrap_or(mid.as_str())) }
                                span class="bc-meta-chip" { (mid) }
                            }
                        } @else {
                            a
                                href=(crate::routes::status::show_status())
                                class="inline-flex items-center gap-2 font-medium text-foreground hover:underline"
                            {
                                span { (inc.monitor_name.as_deref().unwrap_or(mid.as_str())) }
                            }
                        }
                    }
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
                div class="space-y-1" {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Active responders" }
                    p { "Operators viewing this incident." }
                }
                @if session.is_some() {
                    span class="status-pill pill-pending" data-warroom-status="" {
                        span class="beacon-dot beacon-dot-pending" data-warroom-dot="" aria-hidden="true" {}
                        span data-warroom-status-label="" { "Connecting..." }
                    }
                }
            }
            section class="space-y-4 text-sm" {
                div data-warroom-responders="" {
                    @if responders.is_empty() {
                        p class="text-muted-foreground" { "No responders connected." }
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
                                placeholder="Post a note to responders..."
                                class="input flex-1 min-w-0"
                                data-warroom-input="";
                            button type="submit" class="btn-outline btn-sm" data-warroom-send="" { "Send note" }
                        }
                    }
                }
            }
        }

        @if session.is_some() {
            section class="card" {
                header class="space-y-1" {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Post an update" }
                    p { "Update the status, severity, or incident notes." }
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

    let current_path = crate::routes::incidents::show_incident(&inc.id);
    Ok((
        jar,
        shell_themed(
            &ctx,
            &brand,
            &ShellNav::new(session.as_ref(), current_org.as_ref(), &current_path),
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
            "**Root cause** found.\n\nSee [status docs](https://example.com/status) or [dashboard](/dashboard).\n\n<script>alert('xss')</script>\n\nSafe text.",
        )
        .await;

        let public_resp = app.get(&format!("/incidents/{inc_id}")).await;
        public_resp
            .assert_ok()
            .assert_contains("<strong>Root cause</strong>")
            .assert_contains(
                "<a target=\"_blank\" href=\"https://example.com/status\" rel=\"noopener noreferrer ugc\">status docs</a>",
            )
            .assert_contains(
                "<a href=\"/dashboard\" rel=\"noopener noreferrer ugc\">dashboard</a>",
            )
            .assert_contains("Safe text.")
            .assert_contains("class=\"bc-timeline\"")
            .assert_contains("Operators viewing this incident.");
        let public_html = public_resp.text();
        assert!(!public_html.contains("<script>alert"));
        assert!(!public_html.contains("name=\"version\""));
        assert!(!public_html.to_ascii_lowercase().contains("websocket"));

        let cookie = app.acting_as("usr_1", "member").await;
        let auth_resp = app
            .get_with_cookie(&format!("/incidents/{inc_id}"), &cookie)
            .await;
        auth_resp
            .assert_ok()
            .assert_contains("name=\"version\"")
            .assert_contains("value=\"1\"")
            .assert_contains("Acknowledge incident")
            .assert_contains(&format!("/incidents/{inc_id}/ack?"))
            .assert_contains(&format!("/ws/incidents/{inc_id}"));
        assert!(!auth_resp.text().to_ascii_lowercase().contains("websocket"));

        // Once acknowledged, the Acknowledge incident button is no longer rendered.
        let acked_at = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "UPDATE status_incidents SET acknowledged_at = ?, acknowledged_by = 'usr_1' WHERE id = ?",
        )
        .bind(&acked_at)
        .bind(&inc_id)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let acked_resp = app
            .get_with_cookie(&format!("/incidents/{inc_id}"), &cookie)
            .await;
        acked_resp.assert_ok().assert_contains("Acknowledged");
        let acked_html = acked_resp.text();
        assert!(!acked_html.contains("Acknowledge incident"));
        assert!(!acked_html.contains(&format!("/incidents/{inc_id}/ack?")));
    }

    #[tokio::test]
    async fn resolved_incident_omits_redundant_status_pill_and_keeps_severity_badge() {
        let app = crate::test_app().await;
        let inc_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();
        let fp = fingerprint(&["incident", "global", "resolved-detail"]);
        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, \
             fingerprint, version, created_by, resolved_at, created_at, updated_at) \
             VALUES (?, 'Resolved detail', 'resolved-detail', 'minor', 'resolved', \
             'Recovered.', ?, 2, 'usr_1', ?, ?, ?)",
        )
        .bind(&inc_id)
        .bind(&fp)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let html = app
            .get(&format!("/incidents/{inc_id}"))
            .await
            .assert_ok()
            .text();
        assert!(html.contains("severity-badge severity-minor"));
        assert!(html.contains("bc-timeline-node-resolved"));
        assert!(!html.contains("pill-resolved"));
    }

    #[tokio::test]
    async fn unknown_incident_returns_404() {
        let app = crate::test_app().await;
        app.get("/incidents/inc_missing").await.assert_not_found();
    }

    #[tokio::test]
    async fn new_organization_cannot_view_or_update_default_org_incidents() {
        let app = crate::test_app().await;
        let inc_id = seed_incident(&app, "Default org outage details.").await;

        let signup = app
            .post_form(
                "/signup",
                "name=Nora+Ops&organization_name=Northstar&email=nora@example.com&password=strong-password-1",
            )
            .await;
        let nora_cookie = signup.session_cookie().expect("session cookie");

        app.get_with_cookie(&format!("/incidents/{inc_id}"), &nora_cookie)
            .await
            .assert_not_found();

        app.post_form_with_cookie(
            &format!("/incidents/{inc_id}/edit"),
            &nora_cookie,
            "status=resolved&severity=minor&body_md=Should+fail&version=1",
        )
        .await
        .assert_not_found();

        let nora_list = app.get_with_cookie("/incidents", &nora_cookie).await;
        nora_list
            .assert_ok()
            .assert_contains("No incidents recorded");
        assert!(!nora_list.text().contains("API Outage"));
    }
}
