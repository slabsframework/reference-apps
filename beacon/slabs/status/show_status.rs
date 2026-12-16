use axum::{extract::State, http::HeaderMap};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use time::{
    format_description::{well_known::Rfc3339, FormatItem},
    macros::format_description,
    Duration, OffsetDateTime, UtcOffset,
};

use super::_helpers::{
    format_window_uptime_pct, load_or_build_snapshot, render_daily_uptime_strip,
    summarize_snapshot, StatusSnapshot, RECENT_CHECKS_LIMIT,
};
use crate::discovered_slabs::_layout::{
    format_timestamp, icon_alert_triangle, icon_check, icon_chevron_down, icon_close,
    icon_info_circle, load_brand, render_probe_terminal, render_subscribe_cta, resolve_theme,
    shell_themed_with_seo, status_badge, SeedProbe, ShellNav,
};
use crate::discovered_slabs::_limits::ProbeType;
use crate::discovered_slabs::_seo::{build_dashboard_seo, DashboardSeoInput};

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

pub fn slab() -> SlabDef {
    SlabDef::get("/", handle)
        .name("status.show_status")
        .summary("Render the live public status page or JSON status snapshot")
        .public()
}

fn compute_slot_times(
    recent_checked_at: &[String],
    interval_secs: i64,
    fallback_end: &str,
) -> Vec<OffsetDateTime> {
    let step = interval_secs.max(60);
    let mut parsed: Vec<OffsetDateTime> = recent_checked_at
        .iter()
        .filter_map(|raw| OffsetDateTime::parse(raw, &Rfc3339).ok())
        .map(|dt| dt.to_offset(UtcOffset::UTC))
        .collect();
    if parsed.len() > RECENT_CHECKS_LIMIT {
        parsed = parsed.split_off(parsed.len() - RECENT_CHECKS_LIMIT);
    }
    let anchor = parsed
        .first()
        .copied()
        .or_else(|| {
            OffsetDateTime::parse(fallback_end, &Rfc3339)
                .ok()
                .map(|dt| dt.to_offset(UtcOffset::UTC))
        })
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);

    let pad_count = RECENT_CHECKS_LIMIT.saturating_sub(parsed.len());
    let mut slots = Vec::with_capacity(RECENT_CHECKS_LIMIT);
    for idx in 0..pad_count {
        let back = i64::try_from(pad_count - idx).unwrap_or(1);
        slots.push(anchor - Duration::seconds(step.saturating_mul(back)));
    }
    slots.extend(parsed);
    slots
}

fn render_uptime_strip(recent: &[String], slot_times: &[OffsetDateTime]) -> Markup {
    let pad = RECENT_CHECKS_LIMIT.saturating_sub(recent.len());
    maud! {
        div class="uptime-strip" role="img" aria-label="Last 60 checks" {
            @for idx in 0..RECENT_CHECKS_LIMIT {
                @let dt = slot_times.get(idx).copied().unwrap_or(OffsetDateTime::UNIX_EPOCH);
                @let ts = fmt_utc(dt, FMT_FULL_UTC);
                @if idx < pad {
                    span class="uptime-bar uptime-bar-empty" title=(format!("{ts} · No check")) {}
                } @else {
                    @let status = recent.get(idx - pad).map(String::as_str).unwrap_or("pending");
                    @let (cls, lbl) = match status {
                        "up" => ("uptime-bar uptime-bar-up", "Operational"),
                        "degraded" => ("uptime-bar uptime-bar-degraded", "Degraded"),
                        "down" => ("uptime-bar uptime-bar-down", "Down"),
                        _ => ("uptime-bar uptime-bar-empty", "Pending"),
                    };
                    span class=(cls) title=(format!("{ts} · {lbl}")) {}
                }
            }
        }
    }
}

fn render_uptime_axis(slot_times: &[OffsetDateTime]) -> Markup {
    let first = slot_times
        .first()
        .copied()
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let last = slot_times
        .last()
        .copied()
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let multi_day = first.date() != last.date();
    let indices = [0, 15, 30, 45, RECENT_CHECKS_LIMIT - 1];

    maud! {
        div class="uptime-axis" aria-label="Check timeline" {
            @for (pos, &idx) in indices.iter().enumerate() {
                @let dt = slot_times.get(idx).copied().unwrap_or(last);
                @let is_minor = pos == 1 || pos == 3;
                @let cls = if is_minor { "uptime-axis-tick uptime-axis-minor" } else { "uptime-axis-tick" };
                @let label = if multi_day {
                    if pos == 4 { fmt_utc(dt, FMT_MD_HM_UTC) } else { fmt_utc(dt, FMT_MD_HM) }
                } else if pos == 0 || pos == 4 {
                    fmt_utc(dt, FMT_HM_UTC)
                } else {
                    fmt_utc(dt, FMT_HM)
                };
                time class=(cls) datetime=(fmt_utc(dt, FMT_RFC3339_SECS)) title=(fmt_utc(dt, FMT_FULL_UTC)) {
                    (label)
                }
            }
        }
    }
}

fn build_probe_terminal(snapshot: &StatusSnapshot) -> Markup {
    let seeded: Vec<SeedProbe<'_>> = snapshot
        .monitors
        .iter()
        .filter_map(|m| {
            let checked_at = m.last_checked_at.as_deref()?;
            Some(SeedProbe {
                name: &m.name,
                probe_type: &m.probe_type,
                status: &m.status,
                status_code: m.last_status_code,
                latency_ms: m.last_latency_ms,
                checked_at,
            })
        })
        .collect();
    render_probe_terminal(&seeded)
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
) -> SlabResult<(CookieJar, HtmlOrJson<StatusSnapshot>)> {
    let session = ctx.auth.optional_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand(&ctx).await;
    let snapshot = load_or_build_snapshot(&ctx).await?;
    let stats = summarize_snapshot(&snapshot);
    let data_script = json_script("beacon-status-data", &snapshot)?;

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

    let nav =
        ShellNav::new(session.as_ref(), crate::routes::status::show_status()).section("Status");

    let body = HtmlOrJson::negotiate(
        &headers,
        || {
            shell_themed_with_seo(
                &ctx,
                &brand,
                &nav,
                theme,
                &seo,
                flash.as_ref(),
                maud! {
                    (data_script)

                    section class=(hero_cls) data-overall-status=(snapshot.overall_status) {
                        div class="bc-hero-top flex flex-wrap items-start justify-between gap-4" {
                            div class="flex items-center gap-4 min-w-0" {
                                span class=(emblem_cls) aria-hidden="true" {
                                    @match snapshot.overall_status.as_str() {
                                        "major_outage" => { (icon_close("h-5 w-5")) }
                                        "degraded" => { (icon_alert_triangle("h-5 w-5")) }
                                        "maintenance" => { (icon_info_circle("h-5 w-5")) }
                                        _ => { (icon_check("h-5 w-5")) }
                                    }
                                }
                                div class="space-y-0.5 min-w-0" {
                                    h1 class="text-xl sm:text-2xl font-semibold tracking-[-0.025em] text-foreground" {
                                        (snapshot.overall_label)
                                    }
                                    p class="text-sm text-muted-foreground" { (brand.tagline) }
                                }
                            }
                            @if session.is_none() {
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

                        div class="bc-hero-footer" {
                            span {
                                @if stats.total_count > 0 {
                                    (stats.up_count) " of " (stats.total_count) " services up"
                                    @if let Some(ms) = stats.avg_latency {
                                        " · " (ms) " ms average"
                                    }
                                    " · "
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
                                h2 class="text-base font-semibold tracking-[-0.015em]" { "Ongoing incidents" }
                                span class="text-xs font-mono text-muted-foreground" {
                                    (snapshot.active_incidents.len())
                                    @if snapshot.active_incidents.len() == 1 { " incident" } @else { " incidents" }
                                }
                            }

                            div class="bc-panel bc-service-list" {
                                @for inc in &snapshot.active_incidents {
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
                                                    "Updated " (format_timestamp(&inc.updated_at))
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

                    @if !snapshot.active_maintenances.is_empty() {
                        section id="scheduled-maintenance" class="space-y-3" {
                            h2 class="text-base font-semibold tracking-[-0.015em]" { "Scheduled maintenance" }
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
                            h2 class="text-base font-semibold tracking-[-0.015em]" { "Monitored services" }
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
                                    @let daily_pct = format_window_uptime_pct(&monitor.daily_uptimes);
                                    @let has_daily = daily_pct.is_some();
                                    @let uptime_label = daily_pct.or_else(|| {
                                        if monitor.recent_statuses.is_empty() {
                                            None
                                        } else {
                                            let ok = monitor.recent_statuses.iter().filter(|s| s.as_str() == "up").count();
                                            Some(format!("{}%", (ok * 100) / monitor.recent_statuses.len()))
                                        }
                                    });
                                    @let effective_status = if monitor.under_maintenance { "maintenance" } else { monitor.status.as_str() };
                                    @let probe_kind = ProbeType::parse(&monitor.probe_type);
                                    details class="bc-service-row bc-service-disclosure" data-service-card="" {
                                        summary class="bc-service-summary flex flex-col items-stretch sm:flex-row sm:items-center justify-between gap-2.5 sm:gap-x-3 text-sm w-full" {
                                            div class="bc-service-identity min-w-0 w-full sm:w-auto flex-1" {
                                                div class="bc-service-status shrink-0" {
                                                    (status_badge(effective_status))
                                                }
                                                div class="bc-service-title flex items-center gap-2 min-w-0" {
                                                    span class="font-semibold text-foreground truncate" { (monitor.name) }
                                                    @if probe_kind != ProbeType::Http {
                                                        span class="badge-outline font-mono shrink-0" { (probe_kind.badge_label()) }
                                                    }
                                                }
                                                div class="bc-service-url text-xs font-mono text-muted-foreground truncate" { (monitor.url) }
                                            }
                                            div class="flex items-center justify-between sm:justify-end gap-2.5 text-xs text-muted-foreground w-full sm:w-auto shrink-0" {
                                                div class="flex items-center gap-2.5 min-w-0" {
                                                    @if monitor.last_status_code.is_some() || monitor.last_latency_ms.is_some() {
                                                        span class="bc-inline-meta bc-compact-only" {
                                                            @if let Some(code) = monitor.last_status_code {
                                                                span { (probe_kind.code_prefix()) " " (code) }
                                                            }
                                                            @if monitor.last_status_code.is_some() && monitor.last_latency_ms.is_some() {
                                                                span class="bc-inline-meta-sep" aria-hidden="true" { "·" }
                                                            }
                                                            @if let Some(ms) = monitor.last_latency_ms {
                                                                span { (ms) " ms" }
                                                            }
                                                        }
                                                    }
                                                    @if let Some(ref pct) = uptime_label {
                                                        span class="bc-detail-only text-xs font-mono font-semibold text-foreground" {
                                                            (pct) " uptime"
                                                        }
                                                    }
                                                }
                                                div class="flex items-center gap-2 shrink-0" {
                                                    @if probe_kind != ProbeType::Smtp {
                                                        a href=(crate::routes::status::visit_monitor(&monitor.slug))
                                                            class="badge-outline"
                                                            target="_blank"
                                                            rel="nofollow noopener noreferrer"
                                                            aria-label=(format!("Visit {}", monitor.name))
                                                        {
                                                            "Visit"
                                                        }
                                                    }
                                                    span class="bc-service-chevron" aria-hidden="true" {
                                                        (icon_chevron_down("h-4 w-4"))
                                                    }
                                                }
                                            }
                                        }

                                        div class="bc-service-detail space-y-3" {
                                            @if has_daily {
                                                (render_daily_uptime_strip(&monitor.daily_uptimes, today_iso))
                                            } @else {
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
                                            }

                                            div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground" {
                                                div class="flex flex-wrap items-center gap-2" {
                                                    @if monitor.last_status_code.is_some() || monitor.last_latency_ms.is_some() {
                                                        span class="bc-inline-meta" {
                                                            @if let Some(code) = monitor.last_status_code {
                                                                span { (probe_kind.code_prefix()) " " (code) }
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
                                                        span { "Checked " (format_timestamp(ts)) }
                                                    }
                                                }
                                                div class="flex items-center gap-2" {
                                                    a href=(crate::routes::status::show_service(&monitor.slug))
                                                        class="badge-outline"
                                                        aria-label=(format!("History for {}", monitor.name))
                                                    {
                                                        "History"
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
                    }

                    @if session.is_none() {
                        (build_probe_terminal(&snapshot))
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
            .assert_contains("id=\"probe-terminal\"")
            .assert_contains("id=\"subscribe\"")
            .text();
        let services_pos = html.find("id=\"live-status\"").unwrap();
        let terminal_pos = html.find("id=\"probe-terminal\"").unwrap();
        let subscribe_pos = html.find("id=\"subscribe\"").unwrap();
        assert!(!html.contains("id=\"ongoing-incidents\""));
        assert!(services_pos < terminal_pos && terminal_pos < subscribe_pos);
        assert!(!html.contains("Slabs v"));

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

        let outage_html = app.get("/").await.assert_ok().text();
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
    async fn maintenance_masks_down_monitor_and_smtp_renders_smtp_code_prefix() {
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
            .assert_contains("SMTP 250")
            .text();
        assert!(!html.contains("Service outage"));
        assert!(!html.contains("HTTP 250"));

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
}
