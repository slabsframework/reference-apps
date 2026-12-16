use axum::{extract::State, http::HeaderMap};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use time::{
    format_description::{well_known::Rfc3339, FormatItem},
    macros::format_description,
    Duration, OffsetDateTime, UtcOffset,
};

const FMT_FULL_UTC: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none], [year] · [hour]:[minute] UTC");
const FMT_HM_UTC: &[FormatItem<'static>] = format_description!("[hour]:[minute] UTC");
const FMT_HM: &[FormatItem<'static>] = format_description!("[hour]:[minute]");
const FMT_MD_HM_UTC: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none] [hour]:[minute] UTC");
const FMT_MD_HM: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none] [hour]:[minute]");
const FMT_RFC3339_SECS: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");

fn fmt_utc(dt: OffsetDateTime, fmt: &[FormatItem<'static>]) -> String {
    dt.to_offset(UtcOffset::UTC)
        .format(fmt)
        .unwrap_or_else(|_| format_rfc3339(dt))
}

use super::_helpers::{
    empty_snapshot, load_or_build_snapshot, summarize_snapshot, MonitorSummary, StatusSnapshot,
    RECENT_CHECKS_LIMIT,
};
use crate::discovered_slabs::_layout::{
    format_timestamp, icon_alert_triangle, icon_check, icon_chevron_down, icon_close, load_brand,
    load_brand_for_org, render_probe_terminal, render_subscribe_cta, resolve_theme, severity_badge,
    shell_themed_with_seo, status_badge, Brand, SeedProbe, ShellNav,
};
use crate::discovered_slabs::_organizations::{
    resolve_viewer_scope, CurrentOrganization, ViewerScope,
};
use crate::discovered_slabs::_seo::{build_dashboard_seo, DashboardSeoInput, PageSeo};

pub fn slab() -> SlabDef {
    SlabDef::get("/dashboard", handle)
        .name("status.show_status")
        .summary("Render the public status page or JSON status snapshot")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
) -> SlabResult<(CookieJar, HtmlOrJson<StatusSnapshot>)> {
    let viewer = resolve_viewer_scope(&ctx, &jar, &headers).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);

    let theme = resolve_theme(&ctx, &jar);

    let (snapshot, brand) = match &viewer {
        ViewerScope::Organization { org, .. } => (
            load_or_build_snapshot(&ctx, &org.id).await?,
            load_brand_for_org(&ctx, org).await,
        ),
        ViewerScope::NoOrganization { .. } => (empty_snapshot(&ctx), Brand::app_default()),
        ViewerScope::PublicDefault => (
            load_or_build_snapshot(
                &ctx,
                crate::discovered_slabs::_organizations::DEFAULT_ORGANIZATION_ID,
            )
            .await?,
            load_brand(&ctx).await,
        ),
    };
    let data_script = json_script("beacon-status-data", &snapshot)?;

    let stats = summarize_snapshot(&snapshot);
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
            is_authenticated: viewer.session().is_some(),
        },
    );

    let nav = ShellNav::new(
        viewer.session(),
        viewer.org(),
        crate::routes::status::show_status(),
    );
    let body = HtmlOrJson::negotiate(
        &headers,
        || {
            render_status_page(
                &ctx,
                &StatusPageView {
                    brand: &brand,
                    nav: &nav,
                    flash: flash.as_ref(),
                    theme,
                    seo: &seo,
                    snapshot: &snapshot,
                    data_script,
                },
            )
        },
        || snapshot.clone(),
    );

    Ok((jar, body))
}

fn parse_utc(raw: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(raw, &Rfc3339)
        .ok()
        .map(|dt| dt.to_offset(UtcOffset::UTC))
}

fn compute_slot_times(
    recent_checked_at: &[String],
    interval_secs: i64,
    fallback_now: &str,
) -> Vec<OffsetDateTime> {
    let fallback_dt = parse_utc(fallback_now).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let step_secs = interval_secs.max(1);
    let skip = recent_checked_at.len().saturating_sub(RECENT_CHECKS_LIMIT);
    let visible: Vec<OffsetDateTime> = recent_checked_at
        .iter()
        .skip(skip)
        .map(|raw| parse_utc(raw).unwrap_or(fallback_dt))
        .collect();
    let empty_slots = RECENT_CHECKS_LIMIT.saturating_sub(visible.len());

    let mut slots = Vec::with_capacity(RECENT_CHECKS_LIMIT);
    if let Some(&oldest) = visible.first() {
        for idx in 0..empty_slots {
            let offset = i64::try_from(empty_slots.saturating_sub(idx)).unwrap_or(0);
            slots.push(oldest - Duration::seconds(step_secs.saturating_mul(offset)));
        }
        slots.extend(visible);
    } else {
        for idx in 0..RECENT_CHECKS_LIMIT {
            let offset = i64::try_from((RECENT_CHECKS_LIMIT - 1).saturating_sub(idx)).unwrap_or(0);
            slots.push(fallback_dt - Duration::seconds(step_secs.saturating_mul(offset)));
        }
    }
    slots
}

fn render_uptime_strip(recent: &[String], slot_times: &[OffsetDateTime]) -> Markup {
    let skip = recent.len().saturating_sub(RECENT_CHECKS_LIMIT);
    let visible_len = recent.len().min(RECENT_CHECKS_LIMIT);
    let empty_slots = RECENT_CHECKS_LIMIT.saturating_sub(visible_len);
    maud! {
        div class="uptime-strip" aria-label="Last 60 checks" {
            @for _ in 0..empty_slots {
                span class="uptime-bar uptime-bar-empty" title="No check recorded" {}
            }
            @for (idx, status) in recent.iter().skip(skip).enumerate() {
                @let (cls, label) = match status.as_str() {
                    "up" => ("uptime-bar uptime-bar-up", "Operational"),
                    "degraded" => ("uptime-bar uptime-bar-degraded", "Degraded"),
                    _ => ("uptime-bar uptime-bar-down", "Outage"),
                };
                @let title = match slot_times.get(empty_slots + idx) {
                    Some(dt) => format!("{label} · {}", fmt_utc(*dt, FMT_FULL_UTC)),
                    None => label.to_string(),
                };
                span class=(cls) title=(title) {}
            }
        }
    }
}

fn render_uptime_axis(slot_times: &[OffsetDateTime]) -> Markup {
    const TICK_POSITIONS: [usize; 5] = [0, 15, 30, 45, RECENT_CHECKS_LIMIT - 1];
    let multi_day = match (slot_times.first(), slot_times.last()) {
        (Some(first), Some(last)) => (*last - *first).whole_hours().abs() >= 24,
        _ => false,
    };

    maud! {
        div class="uptime-axis" aria-label="Check timeline" {
            @for pos in TICK_POSITIONS {
                @if let Some(dt) = slot_times.get(pos) {
                    @let is_edge = pos == 0 || pos == RECENT_CHECKS_LIMIT - 1;
                    @let is_minor = pos == 15 || pos == 45;
                    @let cls = if is_minor {
                        "uptime-axis-tick uptime-axis-minor"
                    } else {
                        "uptime-axis-tick"
                    };
                    @let label = match (multi_day, is_edge) {
                        (true, true) => fmt_utc(*dt, FMT_MD_HM_UTC),
                        (true, false) => fmt_utc(*dt, FMT_MD_HM),
                        (false, true) => fmt_utc(*dt, FMT_HM_UTC),
                        (false, false) => fmt_utc(*dt, FMT_HM),
                    };
                    @let iso = fmt_utc(*dt, FMT_RFC3339_SECS);
                    @let full = fmt_utc(*dt, FMT_FULL_UTC);
                    time class=(cls) datetime=(iso) title=(full) { (label) }
                }
            }
        }
    }
}

fn build_probe_terminal(snapshot: &StatusSnapshot) -> Markup {
    let mut rows: Vec<&MonitorSummary> = snapshot
        .monitors
        .iter()
        .filter(|m| m.last_checked_at.is_some())
        .collect();
    rows.sort_by(|a, b| a.last_checked_at.cmp(&b.last_checked_at));
    let seeded: Vec<SeedProbe<'_>> = rows
        .into_iter()
        .filter_map(|m| {
            m.last_checked_at.as_deref().map(|checked_at| SeedProbe {
                name: &m.name,
                status: &m.status,
                status_code: m.last_status_code,
                latency_ms: m.last_latency_ms,
                checked_at,
            })
        })
        .collect();
    render_probe_terminal(&seeded)
}

struct StatusPageView<'a> {
    brand: &'a Brand,
    nav: &'a ShellNav<'a>,
    flash: Option<&'a Flash>,
    theme: Theme,
    seo: &'a PageSeo,
    snapshot: &'a StatusSnapshot,
    data_script: Markup,
}

fn render_status_page(ctx: &AppCtx, view: &StatusPageView<'_>) -> Markup {
    let brand = view.brand;
    let nav = view.nav;
    let flash = view.flash;
    let theme = view.theme;
    let seo = view.seo;
    let snapshot = view.snapshot;
    let data_script = &view.data_script;
    let (hero_cls, emblem_cls) = match snapshot.overall_status.as_str() {
        "major_outage" => (
            "bc-hero bc-hero-outage",
            "bc-hero-emblem bc-hero-emblem-down",
        ),
        "degraded" => (
            "bc-hero bc-hero-degraded",
            "bc-hero-emblem bc-hero-emblem-degraded",
        ),
        _ => (
            "bc-hero bc-hero-operational",
            "bc-hero-emblem bc-hero-emblem-up",
        ),
    };

    let stats = summarize_snapshot(snapshot);
    let session = nav.session;
    let is_authenticated = session.is_some();

    shell_themed_with_seo(
        ctx,
        brand,
        &nav.section("Dashboard"),
        theme,
        seo,
        flash,
        maud! {
            (data_script)

            @if !is_authenticated {
                nav aria-label="Breadcrumb" {
                    ol class="bc-breadcrumb" {
                        li {
                            a href=(crate::routes::status::show_home()) class="hover:text-foreground transition-colors" { "Home" }
                        }
                        li aria-hidden="true" { "/" }
                        li aria-current="page" class="text-foreground font-medium" { "Status dashboard" }
                    }
                }
            }

            @if is_authenticated && nav.org.is_none() {
                div class="bc-panel px-6 py-8 text-center space-y-1 text-sm text-muted-foreground" {
                    p class="font-medium text-foreground" { "No organization membership" }
                    p { "You do not belong to an organization." }
                }
            } @else if is_authenticated {
                section class=(hero_cls) data-overall-status=(snapshot.overall_status) {
                    div class="bc-hero-top flex flex-wrap items-start justify-between gap-4" {
                        div class="flex items-center gap-4" {
                            span class=(emblem_cls) aria-hidden="true" {
                                @match snapshot.overall_status.as_str() {
                                    "major_outage" => { (icon_close("h-5 w-5")) }
                                    "degraded" => { (icon_alert_triangle("h-5 w-5")) }
                                    _ => { (icon_check("h-5 w-5")) }
                                }
                            }
                            div class="space-y-0.5" {
                                h1 class="text-xl sm:text-2xl font-semibold tracking-[-0.025em] text-foreground" {
                                    (snapshot.overall_label)
                                }
                                p class="text-sm text-muted-foreground" { (brand.tagline) }
                            }
                        }
                    }

                    div class="bc-metrics-bar" {
                        div class="bc-metric-cell" {
                            span class="bc-metric-label" { "Services healthy" }
                            span class="bc-metric-value" { (stats.up_count) " / " (stats.total_count) }
                        }
                        div class="bc-metric-cell" {
                            span class="bc-metric-label" { "Average latency" }
                            span class="bc-metric-value" {
                                @if let Some(ms) = stats.avg_latency {
                                    (ms) " ms"
                                } @else {
                                    "N/A"
                                }
                            }
                        }
                        div class="bc-metric-cell" {
                            span class="bc-metric-label" { "Active incidents" }
                            span class="bc-metric-value" { (snapshot.active_incidents.len()) }
                        }
                    }

                    div class="bc-hero-footer" {
                        span {
                            "Updated "
                            (format_timestamp(&snapshot.generated_at))
                        }
                        span class="text-xs text-muted-foreground" {
                            "Click any service to expand check history"
                        }
                    }
                }
            }

            section id="live-status" class="space-y-3" {
                div class="flex flex-wrap items-center justify-between gap-3" {
                    div class="flex flex-col gap-1" {
                        div class="flex items-center gap-2.5" {
                            @if is_authenticated {
                                h2 class="text-base font-semibold tracking-[-0.015em]" { "Monitored services" }
                            } @else {
                                h1 class="text-xl sm:text-2xl font-semibold tracking-[-0.025em]" { "Monitored services" }
                                a
                                    href="#probe-terminal"
                                    class="status-pill pill-info hover:opacity-90 transition-opacity"
                                    data-live-badge=""
                                {
                                    span class="beacon-dot beacon-dot-up" aria-hidden="true" {}
                                    span data-live-badge-label="" { "Live" }
                                }
                            }
                        }
                        @if !is_authenticated {
                            p class="text-xs text-muted-foreground" {
                                (snapshot.overall_label)
                                @if stats.total_count > 0 {
                                    " · " (stats.up_count) " of " (stats.total_count) " healthy"
                                }
                                @if let Some(ms) = stats.avg_latency {
                                    " · " (ms) " ms average latency"
                                }
                            }
                        }
                    }
                    div class="flex items-center gap-3" {
                        span class="text-xs font-mono text-muted-foreground" {
                            (snapshot.monitors.len())
                            @if snapshot.monitors.len() == 1 { " service" } @else { " services" }
                        }
                    }
                }

                @if snapshot.monitors.is_empty() {
                    div class="bc-panel px-6 py-10 text-center space-y-2 text-sm text-muted-foreground" {
                        p { "No services are configured yet." }
                        @if nav.org.is_some_and(CurrentOrganization::can_administer) {
                            div class="pt-1" {
                                a href=(crate::routes::monitors::list_monitors()) class="btn-outline btn-sm" {
                                    "Add a monitor"
                                }
                            }
                        }
                    }
                } @else {
                    div class="bc-panel bc-service-list" {
                        @for monitor in &snapshot.monitors {
                            @let uptime_pct = if monitor.recent_statuses.is_empty() {
                                None
                            } else {
                                let ok = monitor.recent_statuses.iter().filter(|s| s.as_str() == "up").count();
                                Some((ok * 100) / monitor.recent_statuses.len())
                            };
                            details class="bc-service-row bc-service-disclosure" data-service-card="" {
                                summary class="bc-service-summary flex flex-wrap items-center justify-between gap-x-3 gap-y-2 text-sm" {
                                    div class="flex items-center gap-3 min-w-0 flex-1" {
                                        (status_badge(&monitor.status))
                                        div class="min-w-0 flex-1" {
                                            div class="font-semibold text-foreground truncate" { (monitor.name) }
                                            div class="text-xs font-mono text-muted-foreground truncate" { (monitor.url) }
                                        }
                                    }
                                    div class="flex flex-wrap items-center gap-2.5 text-xs text-muted-foreground shrink-0" {
                                        @if monitor.last_status_code.is_some() || monitor.last_latency_ms.is_some() {
                                            span class="bc-inline-meta bc-compact-only" {
                                                @if let Some(code) = monitor.last_status_code {
                                                    span { "HTTP " (code) }
                                                }
                                                @if monitor.last_status_code.is_some() && monitor.last_latency_ms.is_some() {
                                                    span class="bc-inline-meta-sep" aria-hidden="true" { "·" }
                                                }
                                                @if let Some(ms) = monitor.last_latency_ms {
                                                    span { (ms) " ms" }
                                                }
                                            }
                                        }
                                        @if let Some(pct) = uptime_pct {
                                            span class="bc-detail-only text-xs font-mono font-semibold text-foreground" {
                                                (pct) "% uptime"
                                            }
                                        }
                                        a href=(crate::routes::status::visit_monitor(&monitor.slug))
                                            class="badge-outline"
                                            target="_blank"
                                            rel="nofollow noopener noreferrer"
                                            aria-label=(format!("Visit {}", monitor.name))
                                        {
                                            "Visit"
                                        }
                                        span class="bc-service-chevron" aria-hidden="true" {
                                            (icon_chevron_down("h-4 w-4"))
                                        }
                                    }
                                }

                                div class="bc-service-detail space-y-3" {
                                    @let slot_times = compute_slot_times(
                                        &monitor.recent_checked_at,
                                        monitor.interval_secs,
                                        monitor
                                            .last_checked_at
                                            .as_deref()
                                            .unwrap_or(&snapshot.generated_at),
                                    );
                                    div {
                                        (render_uptime_strip(&monitor.recent_statuses, &slot_times))
                                        (render_uptime_axis(&slot_times))
                                    }

                                    div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground" {
                                        div class="flex flex-wrap items-center gap-2" {
                                            @if monitor.last_status_code.is_some() || monitor.last_latency_ms.is_some() {
                                                span class="bc-inline-meta" {
                                                    @if let Some(code) = monitor.last_status_code {
                                                        span { "HTTP " (code) }
                                                    }
                                                    @if monitor.last_status_code.is_some() && monitor.last_latency_ms.is_some() {
                                                        span class="bc-inline-meta-sep" aria-hidden="true" { "·" }
                                                    }
                                                    @if let Some(ms) = monitor.last_latency_ms {
                                                        span { (ms) " ms" }
                                                    }
                                                }
                                            }
                                            @if let Some(ref ts) = monitor.last_checked_at {
                                                span {
                                                    "Checked "
                                                    (format_timestamp(ts))
                                                }
                                            }
                                        }
                                        @if session.is_some() {
                                            a href=(crate::routes::monitors::show_monitor(&monitor.id))
                                                class="badge-outline"
                                                aria-label=(format!("Inspect {}", monitor.name))
                                            {
                                                "Inspect"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            @if !is_authenticated {
                (build_probe_terminal(snapshot))
            }

            section id="ongoing-incidents" class="space-y-3" {
                div class="flex flex-wrap items-center justify-between gap-3" {
                    div class="flex items-center gap-2.5" {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "Ongoing incidents" }
                    }
                    div class="flex items-center gap-3" {
                        span class="text-xs font-mono text-muted-foreground" {
                            (snapshot.active_incidents.len())
                            @if snapshot.active_incidents.len() == 1 { " incident" } @else { " incidents" }
                        }
                    }
                }

                @if snapshot.active_incidents.is_empty() {
                    div class="bc-panel px-6 py-8 text-center space-y-1 text-sm text-muted-foreground" {
                        p class="font-medium text-foreground" { "No ongoing incidents" }
                        p {
                            "Unresolved incidents appear here. "
                            a href=(crate::routes::incidents::list_incidents()) class="underline hover:text-foreground transition-colors" {
                                "View incident history"
                            }
                            "."
                        }
                    }
                } @else {
                    div class="bc-panel bc-service-list" {
                        @for inc in &snapshot.active_incidents {
                            article class="bc-service-row bc-incident-row-ongoing flex flex-wrap items-start justify-between gap-4" data-incident-status=(inc.status) {
                                div class="space-y-1.5 min-w-0 flex-1" {
                                    div class="flex flex-wrap items-center gap-2" {
                                        a href=(crate::routes::incidents::show_incident(&inc.id)) class="font-semibold text-foreground hover:underline break-words" {
                                            (inc.title)
                                        }
                                        (status_badge(&inc.status))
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
                                    }
                                }
                                a href=(crate::routes::incidents::show_incident(&inc.id)) class="btn-outline btn-sm" {
                                    "View"
                                }
                            }
                        }
                    }
                }
            }

            @if !is_authenticated {
                (render_subscribe_cta())
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };

    async fn seed_monitor(app: &slabs::test::TestApp, status: &str) -> String {
        let mon_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, position, status, last_status_code, last_latency_ms, last_checked_at, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Core API', 'core-api', 'https://api.example.com/health', 100.0, ?, 200, 42, ?, 1, 'usr_seed', ?, ?)",
        )
        .bind(&mon_id)
        .bind(status)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        mon_id
    }

    #[tokio::test]
    async fn serves_html_and_json_status_snapshots() {
        let app = crate::test_app().await;
        let _mon_id = seed_monitor(&app, "up").await;

        let html_res = app.get("/dashboard").await;
        html_res
            .assert_ok()
            .assert_contains("data-theme=\"system\"")
            .assert_contains("id=\"beacon-status-data\"")
            .assert_contains("Monitored services")
            .assert_contains("id=\"subscriber-email\"")
            .assert_contains("Core API")
            .assert_contains(
                "href=\"/go/core-api\" class=\"badge-outline\" target=\"_blank\" rel=\"nofollow noopener noreferrer\"",
            )
            .assert_contains("data-sse-url=\"/stream/status\"")
            .assert_contains("id=\"probe-terminal\"")
            .assert_contains("data-service-card=\"\"")
            .assert_contains("class=\"uptime-axis\"");
        let anon_html = html_res.text();
        assert!(anon_html.contains("<title>Live status dashboard · Beacon Probes</title>"));
        assert!(anon_html.contains("rel=\"canonical\""));
        assert!(anon_html.contains("name=\"robots\" content=\"index, follow"));
        assert!(anon_html.contains("\"@type\":\"BreadcrumbList\""));
        assert!(anon_html.contains("\"@type\":\"ItemList\""));
        assert_eq!(anon_html.matches("class=\"uptime-axis-tick").count(), 5);
        assert!(!anon_html.contains("name=\"density\""));
        assert!(!anon_html.contains("Uptime monitoring"));
        assert!(!anon_html.contains("How Beacon Probes monitors endpoints"));
        let services_pos = anon_html.find("id=\"live-status\"").unwrap();
        let incidents_pos = anon_html.find("id=\"ongoing-incidents\"").unwrap();
        let terminal_pos = anon_html.find("id=\"probe-terminal\"").unwrap();
        let subscribe_pos = anon_html.find("id=\"subscribe\"").unwrap();
        assert!(
            services_pos < terminal_pos
                && terminal_pos < incidents_pos
                && incidents_pos < subscribe_pos,
            "status page should order monitored services, live probe stream, ongoing incidents, then subscribe CTA"
        );
        assert!(anon_html.contains("Ongoing incidents"));
        assert!(anon_html.contains("No ongoing incidents"));

        // Logged-in operators see the clean status dashboard with expandable compact rows and no marketing pitch, live probe stream widget, or subscribe form
        let authed_cookie = app.acting_as("usr_member", "member").await;
        let authed_res = app.get_with_cookie("/dashboard", &authed_cookie).await;
        authed_res
            .assert_ok()
            .assert_contains("All systems operational")
            .assert_contains("Ongoing incidents")
            .assert_contains("No ongoing incidents")
            .assert_contains("data-service-card=\"\"")
            .assert_contains("Inspect");
        let authed_html = authed_res.text();
        let authed_services_pos = authed_html.find("id=\"live-status\"").unwrap();
        let authed_incidents_pos = authed_html.find("id=\"ongoing-incidents\"").unwrap();
        assert!(
            authed_services_pos < authed_incidents_pos,
            "authenticated dashboard should render ongoing incidents below monitored services"
        );
        assert!(!authed_html.contains("name=\"density\""));
        assert!(authed_html.contains("name=\"robots\" content=\"noindex, nofollow\""));
        assert!(!authed_html.contains("Uptime monitoring"));
        assert!(!authed_html.contains("How Beacon Probes monitors endpoints"));
        assert!(!authed_html.contains("id=\"probe-terminal\""));
        assert!(!authed_html.contains("data-probe-terminal"));
        assert!(!authed_html.contains("data-sse-url=\"/stream/status\""));
        assert!(!authed_html.contains("href=\"#probe-terminal\""));
        assert!(!authed_html.contains("data-live-badge"));
        assert!(!authed_html.contains("id=\"subscriber-email\""));

        let json_req = Request::builder()
            .method(Method::GET)
            .uri("/dashboard")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let json_res = app.request(json_req).await;
        json_res.assert_ok();
        let snapshot: StatusSnapshot = json_res.json();
        assert_eq!(snapshot.overall_status, "operational");
        assert_eq!(snapshot.monitors.len(), 1);
        assert_eq!(snapshot.monitors[0].name, "Core API");
    }

    #[tokio::test]
    async fn redact_dynamic_normalizes_ids_and_timestamps_in_status_snapshot() {
        let app = crate::test_app().await;
        let mon_id = seed_monitor(&app, "up").await;

        let req = Request::builder()
            .method(Method::GET)
            .uri("/dashboard")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::OK);

        let scrubbed = slabs::test::redact_dynamic(&res.text());
        assert!(!scrubbed.contains(&mon_id));
        assert!(scrubbed.contains("mon_<ULID>"));
        assert!(scrubbed.contains("<TIMESTAMP>"));
    }

    #[tokio::test]
    async fn status_strip_shows_up_to_60_most_recent_checks() {
        let app = crate::test_app().await;
        let mon_id = seed_monitor(&app, "up").await;
        let base_time = parse_utc("2026-12-05T07:13:00Z").unwrap();

        // Seed 65 checks spaced 1 minute apart: oldest 5 are "down", index 5 is "degraded", rest "up"
        for i in 0..65usize {
            let chk_id = format!("chk_{i:04}");
            let status = if i < 5 {
                "down"
            } else if i == 5 {
                "degraded"
            } else {
                "up"
            };
            let mins_ago = i64::try_from(64 - i).unwrap();
            let checked_at = format_rfc3339(base_time - Duration::minutes(mins_ago));
            sqlx::query(
                "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, error_message, checked_at)
                 VALUES (?, ?, ?, 200, 12, NULL, ?)",
            )
            .bind(&chk_id)
            .bind(&mon_id)
            .bind(status)
            .bind(&checked_at)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        let json_req = Request::builder()
            .method(Method::GET)
            .uri("/dashboard")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let json_res = app.request(json_req).await;
        json_res.assert_ok();
        let snapshot: StatusSnapshot = json_res.json();
        assert_eq!(snapshot.monitors[0].recent_statuses.len(), 60);
        assert_eq!(snapshot.monitors[0].recent_checked_at.len(), 60);
        assert_eq!(snapshot.monitors[0].recent_statuses[0], "degraded");
        assert_eq!(snapshot.monitors[0].recent_statuses[59], "up");
        assert!(!snapshot.monitors[0]
            .recent_statuses
            .iter()
            .any(|s| s == "down"));

        let html_res = app.get("/dashboard").await;
        html_res
            .assert_ok()
            .assert_contains(">06:14 UTC</time>")
            .assert_contains(">06:29</time>")
            .assert_contains(">06:44</time>")
            .assert_contains(">06:59</time>")
            .assert_contains(">07:13 UTC</time>");
        let html = html_res.text();
        assert_eq!(
            html.matches("class=\"uptime-bar uptime-bar-empty\"")
                .count(),
            0
        );
        assert_eq!(
            html.matches("class=\"uptime-bar uptime-bar-degraded\"")
                .count(),
            1
        );
        assert_eq!(
            html.matches("class=\"uptime-bar uptime-bar-up\"").count(),
            59
        );
    }

    #[test]
    fn uptime_axis_extrapolates_partial_history_and_formats_multiday_spans() {
        let partial = vec![
            "2026-12-05T07:11:00Z".to_string(),
            "2026-12-05T07:12:00Z".to_string(),
            "2026-12-05T07:13:00Z".to_string(),
        ];
        let slots = compute_slot_times(&partial, 60, "2026-12-05T07:13:00Z");
        assert_eq!(slots.len(), 60);
        let axis_html = render_uptime_axis(&slots).into_string();
        assert!(axis_html.contains(">06:14 UTC</time>"));
        assert!(axis_html.contains(">06:44</time>"));
        assert!(axis_html.contains(">07:13 UTC</time>"));

        let hourly_slots = compute_slot_times(&[], 3600, "2026-12-05T07:00:00Z");
        let multiday_html = render_uptime_axis(&hourly_slots).into_string();
        assert!(multiday_html.contains(">Dec 2 20:00 UTC</time>"));
        assert!(multiday_html.contains(">Dec 5 07:00 UTC</time>"));
    }

    async fn seed_incident(
        app: &slabs::test::TestApp,
        inc_id: &str,
        title: &str,
        severity: &str,
        status: &str,
        acknowledged_at: Option<&str>,
        resolved_at: Option<&str>,
    ) {
        let now = app.ctx.clock.now_rfc3339();
        let slug_val = slug::slugify(title);
        let fp = fingerprint(&["incident", "global", &slug_val, inc_id]);
        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, \
             fingerprint, version, acknowledged_at, resolved_at, created_by, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, 'Details.', ?, 1, ?, ?, 'usr_1', ?, ?)",
        )
        .bind(inc_id)
        .bind(title)
        .bind(&slug_val)
        .bind(severity)
        .bind(status)
        .bind(&fp)
        .bind(acknowledged_at)
        .bind(resolved_at)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn ongoing_incidents_card_shows_only_unresolved_incidents_below_monitored_services() {
        let app = crate::test_app().await;
        let _mon_id = seed_monitor(&app, "up").await;
        let now = app.ctx.clock.now_rfc3339();

        seed_incident(
            &app,
            "inc_inv",
            "Checkout API errors",
            "critical",
            "investigating",
            None,
            None,
        )
        .await;
        seed_incident(
            &app,
            "inc_ident",
            "EU webhook delays",
            "major",
            "identified",
            Some(&now),
            None,
        )
        .await;
        seed_incident(
            &app,
            "inc_mon",
            "Search indexing lag",
            "minor",
            "monitoring",
            None,
            None,
        )
        .await;
        seed_incident(
            &app,
            "inc_done",
            "Resolved DNS blip",
            "major",
            "resolved",
            None,
            Some(&now),
        )
        .await;

        let cookie = app.acting_as("usr_member", "member").await;
        for html in [
            app.get("/dashboard").await.assert_ok().text(),
            app.get_with_cookie("/dashboard", &cookie)
                .await
                .assert_ok()
                .text(),
        ] {
            let services_pos = html.find("id=\"live-status\"").unwrap();
            let incidents_pos = html.find("id=\"ongoing-incidents\"").unwrap();
            assert!(services_pos < incidents_pos);

            let incidents_section = &html[incidents_pos..];
            assert!(incidents_section.contains("Ongoing incidents"));
            assert!(incidents_section.contains("3 incidents"));
            assert_eq!(
                incidents_section.matches("bc-incident-row-ongoing").count(),
                3
            );
            assert!(incidents_section.contains("Checkout API errors"));
            assert!(incidents_section.contains("href=\"/incidents/inc_inv\""));
            assert!(incidents_section.contains("Investigating"));
            assert!(incidents_section.contains("EU webhook delays"));
            assert!(incidents_section.contains("href=\"/incidents/inc_ident\""));
            assert!(incidents_section.contains("Identified"));
            assert!(incidents_section.contains("Acknowledged"));
            assert!(incidents_section.contains("Search indexing lag"));
            assert!(incidents_section.contains("href=\"/incidents/inc_mon\""));
            assert!(incidents_section.contains("Monitoring"));
            assert!(!incidents_section.contains("No ongoing incidents"));
            assert!(!html.contains("Resolved DNS blip"));
            assert!(!html.contains("inc_done"));
        }

        // Only resolved incidents present -> empty state renders cleanly.
        let resolved_only_app = crate::test_app().await;
        let _mon_id = seed_monitor(&resolved_only_app, "up").await;
        let resolved_now = resolved_only_app.ctx.clock.now_rfc3339();
        seed_incident(
            &resolved_only_app,
            "inc_old",
            "Past database maintenance",
            "minor",
            "resolved",
            None,
            Some(&resolved_now),
        )
        .await;

        let empty_html = resolved_only_app.get("/dashboard").await.assert_ok().text();
        assert!(empty_html.contains("Ongoing incidents"));
        assert!(empty_html.contains("0 incidents"));
        assert!(empty_html.contains("No ongoing incidents"));
        assert!(!empty_html.contains("Past database maintenance"));
    }

    #[tokio::test]
    async fn new_signup_and_invitation_dashboards_are_isolated_from_default_probes_org() {
        let app = crate::test_app().await;
        let _default_mon = seed_monitor(&app, "up").await;
        seed_incident(
            &app,
            "inc_default",
            "Default org outage",
            "major",
            "investigating",
            None,
            None,
        )
        .await;

        let signup = app
            .post_form(
                "/signup",
                "name=Nora+Ops&email=nora@example.com&password=strong-password-1",
            )
            .await;
        signup.assert_redirect("/dashboard");
        let nora_cookie = signup.session_cookie().expect("session cookie");

        let nora_dash = app.get_with_cookie("/dashboard", &nora_cookie).await;
        nora_dash
            .assert_ok()
            .assert_contains("Nora's Organization")
            .assert_contains("No services are configured yet.")
            .assert_contains("Add a monitor")
            .assert_contains("No ongoing incidents");
        let nora_html = nora_dash.text();
        assert!(!nora_html.contains("Core API"));
        assert!(!nora_html.contains("Default org outage"));

        app.post_plain_form_with_cookie(
            "/monitors",
            &nora_cookie,
            "name=Northstar+API&url=https%3A%2F%2Fexample.com%2Fnorthstar",
        )
        .await;

        let nora_dash_after = app.get_with_cookie("/dashboard", &nora_cookie).await;
        nora_dash_after.assert_ok().assert_contains("Northstar API");
        assert!(!nora_dash_after.text().contains("Core API"));

        // Public dashboard stays scoped to the default Beacon Probes org
        let public_dash = app.get("/dashboard").await;
        public_dash
            .assert_ok()
            .assert_contains("Core API")
            .assert_contains("Default org outage");
        assert!(!public_dash.text().contains("Northstar API"));

        // Someone joining Northstar via an invitation joins only Northstar, not Beacon Probes
        sqlx::query("UPDATE users SET email_verified_at = ? WHERE email = 'nora@example.com'")
            .bind(app.ctx.clock.now_rfc3339())
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        app.post_form_with_cookie(
            "/organization/invitations",
            &nora_cookie,
            "email=teammate@example.com&role=member",
        )
        .await
        .assert_redirect("/organization");
        let (invitation_id,): (String,) = sqlx::query_as(
            "SELECT id FROM organization_invitations WHERE email = 'teammate@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        let token =
            crate::discovered_slabs::_organizations::sign_invitation(&app.ctx, &invitation_id)
                .unwrap();

        let invite_signup = app
            .post_form(
                "/signup",
                &format!(
                    "name=Sam+Member&email=teammate@example.com&password=strong-password-2&invitation={token}"
                ),
            )
            .await;
        invite_signup.assert_redirect("/dashboard");
        let sam_cookie = invite_signup.session_cookie().expect("sam session cookie");

        let sam_dash = app.get_with_cookie("/dashboard", &sam_cookie).await;
        sam_dash
            .assert_ok()
            .assert_contains("Nora's Organization")
            .assert_contains("Northstar API");
        assert!(!sam_dash.text().contains("Core API"));
        assert!(!sam_dash.text().contains("Default org outage"));

        let sam_orgs: Vec<(String, String)> = sqlx::query_as(
            "SELECT o.name, m.role \
             FROM organization_members m \
             JOIN organizations o ON o.id = m.organization_id \
             JOIN users u ON u.id = m.user_id \
             WHERE u.email = 'teammate@example.com'",
        )
        .fetch_all(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(
            sam_orgs,
            vec![("Nora's Organization".to_string(), "member".to_string())]
        );
    }

    #[tokio::test]
    async fn bearer_dashboard_request_scopes_to_token_organization_and_rejects_invalid_token() {
        let app = crate::test_app().await;
        let _default_mon = seed_monitor(&app, "up").await;

        let signup = app
            .post_form(
                "/signup",
                "name=Token+Admin&organization_name=Token+Org&email=tok-dash@example.com&password=strong-password-1",
            )
            .await;
        let cookie = signup.session_cookie().expect("session cookie");

        let token_res = app
            .post_json_with_cookie(
                "/api/tokens",
                &cookie,
                &serde_json::json!({
                    "description": "Read status",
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
            "/monitors",
            &cookie,
            "name=Token+API&url=https%3A%2F%2Ftoken.example.com%2Fhealth",
        )
        .await;

        let req = Request::builder()
            .method(Method::GET)
            .uri("/dashboard")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let snap: StatusSnapshot = app.request(req).await.assert_ok().json();
        assert_eq!(snap.monitors.len(), 1);
        assert_eq!(snap.monitors[0].name, "Token API");

        let bad_req = Request::builder()
            .method(Method::GET)
            .uri("/dashboard")
            .header(header::AUTHORIZATION, "Bearer slb_invalid_token")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        app.request(bad_req).await.assert_unauthorized();
    }
}
