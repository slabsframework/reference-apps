use axum::{extract::State, http::HeaderMap};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use super::_helpers::{
    load_or_build_snapshot, render_daily_uptime_strip, summarize_snapshot, ActiveIncident,
    StatusSnapshot,
};
use crate::discovered_slabs::_layout::{
    format_timestamp, icon_alert_triangle, icon_check, icon_close, icon_info_circle, load_brand,
    load_viewer, render_subscribe_cta, shell_with_seo, status_badge, ShellNav,
};
use crate::discovered_slabs::_limits::format_downtime_duration;
use crate::discovered_slabs::_seo::{build_dashboard_seo, DashboardSeoInput};

pub fn slab() -> SlabDef {
    SlabDef::get("/", handle)
        .name("status.show_status")
        .summary("Render the live public status page or JSON status snapshot")
        .public()
}

/// The promised update time while it is still ahead. Stored times are UTC RFC 3339,
/// so they compare as strings. A passed promise is hidden rather than shown as overdue.
fn upcoming_update<'a>(inc: &'a ActiveIncident, now: &str) -> Option<&'a str> {
    inc.next_update_at.as_deref().filter(|next| *next > now)
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
) -> SlabResult<(CookieJar, HtmlOrJson<StatusSnapshot>)> {
    let session = ctx.auth.optional_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let brand = load_brand(&ctx).await;
    let viewer = load_viewer(&ctx, session.as_ref()).await;
    let snapshot = load_or_build_snapshot(&ctx).await?;
    let stats = summarize_snapshot(&snapshot);
    let data_script = json_script("beacon-status-data", &snapshot)?;
    let now = ctx.clock.now_rfc3339();

    let service_pairs: Vec<(&str, &str)> = snapshot
        .monitors
        .iter()
        .map(|m| (m.name.as_str(), m.url.as_str()))
        .collect();
    let seo = build_dashboard_seo(
        &ctx,
        &headers,
        &DashboardSeoInput {
            site_name: &brand.site_name,
            tagline: &brand.tagline,
            overall_label: &snapshot.overall_label,
            generated_at: &snapshot.generated_at,
            up_count: stats.up_count,
            total_count: stats.total_count,
            services: &service_pairs,
            is_authenticated: session.is_some(),
        },
    );

    let (hero_cls, emblem_cls) = match snapshot.overall_status.as_str() {
        "major_outage" => (
            "bc-hero bc-hero-outage",
            "bc-hero-emblem bc-hero-emblem-down",
        ),
        "degraded" => (
            "bc-hero bc-hero-degraded",
            "bc-hero-emblem bc-hero-emblem-degraded",
        ),
        "maintenance" => ("bc-hero", "bc-hero-emblem bc-hero-emblem-maint"),
        _ => (
            "bc-hero bc-hero-operational",
            "bc-hero-emblem bc-hero-emblem-up",
        ),
    };

    // The hero quotes the team's latest words when something is wrong, so visitors read
    // what is happening before any service list.
    let lead_incident = snapshot.active_incidents.first();
    let lead_maintenance = snapshot
        .active_maintenances
        .iter()
        .find(|m| m.status == "in_progress");

    let nav = ShellNav::new(session.as_ref(), crate::routes::status::show_status())
        .viewer(viewer.as_ref())
        .section("Status");

    let body = HtmlOrJson::negotiate(
        &headers,
        || {
            shell_with_seo(
                &ctx,
                &brand,
                &nav,
                &seo,
                flash.as_ref(),
                maud! {
                    (data_script)

                    section class=(hero_cls) data-overall-status=(snapshot.overall_status) {
                        div class="bc-hero-top flex items-start gap-4 min-w-0" {
                            span class=(emblem_cls) aria-hidden="true" {
                                @match snapshot.overall_status.as_str() {
                                    "major_outage" => { (icon_close("h-5 w-5")) }
                                    "degraded" => { (icon_alert_triangle("h-5 w-5")) }
                                    "maintenance" => { (icon_info_circle("h-5 w-5")) }
                                    _ => { (icon_check("h-5 w-5")) }
                                }
                            }
                            div class="space-y-1 min-w-0" {
                                h1 class="text-foreground" { (snapshot.overall_label) }
                                @if let Some(inc) = lead_incident {
                                    p class="text-foreground max-w-[65ch]" data-hero-update="" {
                                        span class="font-semibold" { (inc.title) ": " }
                                        (html::markdown_to_plain_text(&inc.body_md))
                                    }
                                    @if let Some(next) = upcoming_update(inc, &now) {
                                        p class="text-sm text-muted-foreground" {
                                            "Next update by " (format_timestamp(next))
                                        }
                                    }
                                } @else if let Some(m) = lead_maintenance {
                                    p class="text-foreground max-w-[65ch]" data-hero-update="" {
                                        span class="font-semibold" { (m.title) }
                                        " runs until " (format_timestamp(&m.ends_at)) "."
                                    }
                                } @else {
                                    p class="text-muted-foreground" { (brand.tagline) }
                                }
                            }
                        }

                        div class="bc-hero-footer" {
                            span {
                                @if stats.total_count > 0 {
                                    (stats.up_count) " of " (stats.total_count) " services up · "
                                }
                                "Updated " (format_timestamp(&snapshot.generated_at))
                            }
                            @if session.is_some() {
                                a href=(crate::routes::incidents::list_incidents()) class="underline underline-offset-4 hover:text-foreground transition-colors" {
                                    "Post incident or maintenance"
                                }
                            } @else {
                                a href=(crate::routes::incidents::list_incidents()) class="underline underline-offset-4 hover:text-foreground transition-colors" {
                                    "Incident history"
                                }
                            }
                        }
                    }

                    @if !snapshot.active_incidents.is_empty() {
                        section id="ongoing-incidents" class="space-y-3" {
                            div class="flex flex-wrap items-center justify-between gap-3" {
                                h2 { "Ongoing incidents" }
                                span class="text-xs font-mono text-muted-foreground" {
                                    (snapshot.active_incidents.len())
                                    @if snapshot.active_incidents.len() == 1 { " incident" } @else { " incidents" }
                                }
                            }

                            div class="bc-panel bc-service-list" {
                                @for inc in &snapshot.active_incidents {
                                    @let started = format_downtime_duration(&inc.created_at, &now);
                                    article class="bc-service-row bc-incident-row-ongoing space-y-2" data-incident-status=(inc.status) {
                                        div class="flex items-start justify-between gap-3" {
                                            a href=(crate::routes::incidents::show_incident(&inc.id)) class="font-semibold text-foreground hover:underline break-words min-w-0 flex-1" {
                                                (inc.title)
                                            }
                                            (status_badge(&inc.status))
                                        }
                                        div class="flex flex-col sm:flex-row sm:items-end justify-between gap-3 sm:gap-4" {
                                            div class="space-y-1.5 min-w-0 flex-1" {
                                                @if !inc.monitor_names.is_empty() {
                                                    p class="text-xs font-mono text-muted-foreground" {
                                                        "Affected: " (inc.monitor_names.join(", "))
                                                    }
                                                }
                                                p class="text-sm text-muted-foreground max-w-[65ch]" { (html::markdown_to_plain_text(&inc.body_md)) }
                                                p class="text-xs text-muted-foreground" {
                                                    @if let Some(ref ago) = started {
                                                        "Started " (ago) " ago · "
                                                    }
                                                    "Updated " (format_timestamp(&inc.updated_at))
                                                    @if let Some(next) = upcoming_update(inc, &now) {
                                                        " · Next update by " (format_timestamp(next))
                                                    }
                                                }
                                            }
                                            div class="flex items-center justify-end w-full sm:w-auto shrink-0" {
                                                a href=(crate::routes::incidents::show_incident(&inc.id)) class="btn-outline btn-sm shrink-0" {
                                                    "Read updates"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    @if !snapshot.active_maintenances.is_empty() {
                        section id="scheduled-maintenance" class="space-y-3" {
                            h2 { "Scheduled maintenance" }
                            div class="bc-panel bc-service-list" {
                                @for m in &snapshot.active_maintenances {
                                    article class="bc-service-row space-y-1.5" {
                                        div class="flex flex-wrap items-center gap-2.5" {
                                            span class="status-pill pill-info" {
                                                @if m.status == "in_progress" { "In progress" } @else { "Scheduled" }
                                            }
                                            span class="font-semibold text-foreground" { (m.title) }
                                        }
                                        @if !m.monitor_names.is_empty() {
                                            p class="text-xs font-mono text-muted-foreground" {
                                                "Affected: " (m.monitor_names.join(", "))
                                            }
                                        }
                                        @if !m.body_md.trim().is_empty() {
                                            p class="text-sm text-muted-foreground max-w-[65ch]" { (m.body_md) }
                                        }
                                        p class="text-xs text-muted-foreground" {
                                            (format_timestamp(&m.starts_at)) " to " (format_timestamp(&m.ends_at))
                                        }
                                    }
                                }
                            }
                        }
                    }

                    section id="live-status" class="space-y-3" {
                        div class="flex flex-wrap items-center justify-between gap-3" {
                            h2 { "Services" }
                            span class="text-xs font-mono text-muted-foreground" {
                                (snapshot.monitors.len())
                                @if snapshot.monitors.len() == 1 { " service" } @else { " services" }
                            }
                        }

                        @if snapshot.monitors.is_empty() {
                            @if session.is_some() {
                                section class="card" {
                                    header class="space-y-1" {
                                        h3 class="text-base font-semibold" { "Add your first monitor" }
                                        p { "Paste any website or API URL below. Beacon checks it right away and every 60 seconds after that." }
                                    }
                                    section {
                                        form
                                            method="post"
                                            action=(crate::routes::monitors::create_monitor())
                                            class="flex flex-col sm:flex-row gap-2.5"
                                        {
                                            input type="hidden" name="return_to" value="/";
                                            label for="first-monitor-url" class="sr-only" { "Website URL" }
                                            input
                                                id="first-monitor-url"
                                                name="url"
                                                type="text"
                                                required
                                                autofocus
                                                placeholder="https://example.com"
                                                class="input flex-1 min-w-0";
                                            button type="submit" class="btn-primary sm:w-auto" { "Start monitoring" }
                                        }
                                    }
                                }
                            } @else {
                                div class="bc-panel px-6 py-10 text-center text-sm text-muted-foreground" {
                                    p { "No services monitored yet." }
                                }
                            }
                        } @else {
                            div class="bc-panel bc-service-list" {
                                @let today_iso = snapshot.generated_at.get(..10).unwrap_or("1970-01-01");
                                @for monitor in &snapshot.monitors {
                                    @let effective_status = if monitor.under_maintenance { "maintenance" } else { monitor.status.as_str() };
                                    article class="bc-service-row space-y-3" data-service-row="" {
                                        div class="flex items-center justify-between gap-3 min-w-0" {
                                            div class="flex items-center gap-2.5 min-w-0" {
                                                (status_badge(effective_status))
                                                a href=(crate::routes::status::show_service(&monitor.slug))
                                                    class="font-semibold text-foreground hover:underline truncate"
                                                {
                                                    (monitor.name)
                                                }
                                            }
                                            @if session.is_some() {
                                                a href=(crate::routes::monitors::show_monitor(&monitor.id))
                                                    class="badge-outline shrink-0"
                                                    aria-label=(format!("Details for {}", monitor.name))
                                                {
                                                    "Details"
                                                }
                                            }
                                        }
                                        (render_daily_uptime_strip(&monitor.daily_uptimes, today_iso))
                                    }
                                }
                            }
                        }
                    }

                    @if session.is_none() {
                        (render_subscribe_cta())
                    }
                },
            )
        },
        || snapshot.clone(),
    );

    Ok((jar, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Duration;

    fn strip_scripts(html: &str) -> String {
        let mut out = String::with_capacity(html.len());
        let mut rest = html;
        while let Some(start) = rest.find("<script") {
            out.push_str(&rest[..start]);
            rest = rest[start..]
                .find("</script>")
                .map_or("", |end| &rest[start + end + "</script>".len()..]);
        }
        out.push_str(rest);
        out
    }
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };

    #[tokio::test]
    async fn root_renders_live_status_page_with_maintenance_and_json_api() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let mon_id = id::new("mon");
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, position, status, last_status_code, last_latency_ms, last_checked_at, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Core API', 'core-api', 'https://api.example.com/health', 100.0, 'up', 200, 42, ?, 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let html = app
            .get("/")
            .await
            .assert_ok()
            .assert_contains("All systems operational")
            .assert_contains("Core API")
            .assert_contains("id=\"subscribe\"")
            .text();
        let services_pos = html.find("id=\"live-status\"").unwrap();
        let subscribe_pos = html.find("id=\"subscribe\"").unwrap();
        assert!(!html.contains("id=\"ongoing-incidents\""));
        assert!(services_pos < subscribe_pos);
        assert!(!html.contains("Slabs v"));
        // Visitors see plain service rows: no live check log, endpoint URL, or latency.
        // The JSON data and SEO scripts still carry the URL for API clients.
        let visible = strip_scripts(&html);
        assert!(!visible.contains("probe-terminal"));
        assert!(!visible.contains("https://api.example.com/health"));
        assert!(!visible.contains("42 ms"));

        let inc_id = id::new("inc");
        sqlx::query(
            "INSERT INTO status_incidents (id, monitor_id, title, slug, severity, status, body_md, fingerprint, created_by, created_at, updated_at) \
             VALUES (?, ?, 'Core API down', 'core-api-down', 'major', 'down', 'Investigating elevated error rate.', 'fp_core_api_down', 'usr_1', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        app.ctx
            .cache
            .delete(crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY)
            .await
            .unwrap();

        let outage_html = app
            .get("/")
            .await
            .assert_ok()
            .assert_contains("data-hero-update")
            .assert_contains("Investigating elevated error rate.")
            .assert_contains("Read updates")
            .assert_contains("Started less than a minute ago")
            .text();
        let incidents_pos = outage_html.find("id=\"ongoing-incidents\"").unwrap();
        let outage_services_pos = outage_html.find("id=\"live-status\"").unwrap();
        assert!(incidents_pos < outage_services_pos);

        // Clean up active incident before asserting the JSON operational snapshot below.
        sqlx::query("DELETE FROM status_incidents WHERE id = ?")
            .bind(&inc_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        app.ctx
            .cache
            .delete(crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY)
            .await
            .unwrap();

        let json_req = Request::builder()
            .method(Method::GET)
            .uri("/")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let snapshot: StatusSnapshot = app.request(json_req).await.assert_ok().json();
        assert_eq!(snapshot.overall_status, "operational");
        assert_eq!(snapshot.monitors.len(), 1);
    }

    #[tokio::test]
    async fn maintenance_masks_down_monitor_and_leads_hero_with_the_window() {
        let app = crate::test_app().await;
        let now_dt = app.ctx.clock.now();
        let now = format_rfc3339(now_dt);
        let ends = format_rfc3339(now_dt + Duration::minutes(30));
        let mon_id = id::new("mon");
        let maint_id = id::new("mnt");

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, probe_type, position, status, last_status_code, last_latency_ms, last_checked_at, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Mail Relay', 'mail-relay', 'mail.example.com:25', 'smtp', 100.0, 'down', 250, 28, ?, 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO maintenances (id, title, body_md, starts_at, ends_at, status, created_by, created_at, updated_at) \
             VALUES (?, 'Relay upgrade', 'Updating mail server.', ?, ?, 'in_progress', 'usr_1', ?, ?)",
        )
        .bind(&maint_id)
        .bind(&now)
        .bind(&ends)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query("INSERT INTO maintenance_monitors (maintenance_id, monitor_id) VALUES (?, ?)")
            .bind(&maint_id)
            .bind(&mon_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        let html = app
            .get("/")
            .await
            .assert_ok()
            .assert_contains("Maintenance in progress")
            .assert_contains("Relay upgrade")
            .assert_contains(" runs until ")
            .text();
        assert!(!html.contains("Service outage"));
        assert!(!html.contains("SMTP 250"));

        let json_req = Request::builder()
            .method(Method::GET)
            .uri("/")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let snapshot: StatusSnapshot = app.request(json_req).await.assert_ok().json();
        assert_eq!(snapshot.overall_status, "maintenance");
        assert!(snapshot.monitors[0].under_maintenance);
    }

    #[tokio::test]
    async fn shows_promised_next_update_only_while_it_is_ahead() {
        let app = crate::test_app().await;
        let now_dt = app.ctx.clock.now();
        let now = format_rfc3339(now_dt);
        let ahead = format_rfc3339(now_dt + Duration::minutes(30));
        let passed = format_rfc3339(now_dt - Duration::minutes(5));
        let insert = |id: &'static str, next: String| {
            let now = now.clone();
            let db = app.ctx.db.writer().clone();
            async move {
                sqlx::query(
                    "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, fingerprint, next_update_at, created_by, created_at, updated_at) \
                     VALUES (?, ?, ?, 'major', 'down', 'Rolling back.', ?, ?, 'usr_1', ?, ?)",
                )
                .bind(id)
                .bind(format!("Title {id}"))
                .bind(id)
                .bind(format!("fp_{id}"))
                .bind(next)
                .bind(&now)
                .bind(&now)
                .execute(&db)
                .await
                .unwrap();
            }
        };
        insert("inc_ahead", ahead).await;
        let html = app.get("/").await.assert_ok().text();
        assert!(html.contains("Next update by"));

        sqlx::query("UPDATE status_incidents SET next_update_at = ? WHERE id = 'inc_ahead'")
            .bind(&passed)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        app.ctx
            .cache
            .delete(crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY)
            .await
            .unwrap();
        let html = app.get("/").await.assert_ok().text();
        assert!(!html.contains("Next update by"));
    }
}
