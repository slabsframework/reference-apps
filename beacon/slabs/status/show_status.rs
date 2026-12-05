use axum::{extract::State, http::HeaderMap};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    format_timestamp, load_brand, render_marketing_bento, render_marketing_hero,
    render_probe_terminal, render_subscribe_cta, resolve_theme, shell_themed, status_badge, Brand,
    SeedProbe,
};

const STATUS_CACHE_KEY: &str = "beacon:status_summary";
const STATUS_CACHE_TTL_SECS: i64 = 15;

pub fn slab() -> SlabDef {
    SlabDef::get("/", handle)
        .name("status.show_status")
        .summary("Render the public status page or JSON status snapshot")
        .public()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorSummary {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub url: String,
    pub status: String,
    pub last_status_code: Option<i64>,
    pub last_latency_ms: Option<i64>,
    pub last_checked_at: Option<String>,
    #[serde(default)]
    pub recent_statuses: Vec<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct MonitorRow {
    id: String,
    name: String,
    slug: String,
    url: String,
    status: String,
    last_status_code: Option<i64>,
    last_latency_ms: Option<i64>,
    last_checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ActiveIncident {
    pub id: String,
    pub title: String,
    pub slug: String,
    pub severity: String,
    pub status: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub overall_status: String,
    pub overall_label: String,
    pub generated_at: String,
    pub monitors: Vec<MonitorSummary>,
    pub active_incidents: Vec<ActiveIncident>,
}

async fn load_or_build_snapshot(ctx: &AppCtx) -> SlabResult<StatusSnapshot> {
    if let Some(cached) = ctx
        .cache
        .get_json::<StatusSnapshot>(STATUS_CACHE_KEY)
        .await?
    {
        return Ok(cached);
    }

    let monitor_rows: Vec<MonitorRow> = sqlx::query_as(
        "SELECT id, name, slug, url, status, last_status_code, last_latency_ms, last_checked_at
         FROM monitors
         WHERE enabled = 1
         ORDER BY position ASC, id ASC",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let mut monitors = Vec::with_capacity(monitor_rows.len());
    for row in monitor_rows {
        let mut history: Vec<(String,)> = sqlx::query_as(
            "SELECT status
             FROM check_results
             WHERE monitor_id = ?
             ORDER BY id DESC
             LIMIT 20",
        )
        .bind(&row.id)
        .fetch_all(ctx.db.reader())
        .await?;
        history.reverse();
        let recent_statuses = history.into_iter().map(|(s,)| s).collect();
        monitors.push(MonitorSummary {
            id: row.id,
            name: row.name,
            slug: row.slug,
            url: row.url,
            status: row.status,
            last_status_code: row.last_status_code,
            last_latency_ms: row.last_latency_ms,
            last_checked_at: row.last_checked_at,
            recent_statuses,
        });
    }

    let active_incidents: Vec<ActiveIncident> = sqlx::query_as(
        "SELECT id, title, slug, severity, status, created_at
         FROM status_incidents
         WHERE status IN ('investigating', 'identified', 'monitoring')
         ORDER BY created_at DESC
         LIMIT 10",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let has_outage = monitors.iter().any(|m| m.status == "down")
        || active_incidents
            .iter()
            .any(|inc| inc.severity == "critical" || inc.severity == "major");
    let has_degraded =
        monitors.iter().any(|m| m.status == "degraded") || !active_incidents.is_empty();

    let (overall_status, overall_label) = if has_outage {
        ("major_outage".to_string(), "Major outage".to_string())
    } else if has_degraded {
        ("degraded".to_string(), "Degraded performance".to_string())
    } else {
        (
            "operational".to_string(),
            "All systems operational".to_string(),
        )
    };

    let snapshot = StatusSnapshot {
        overall_status,
        overall_label,
        generated_at: ctx.clock.now_rfc3339(),
        monitors,
        active_incidents,
    };

    ctx.cache
        .set_json(STATUS_CACHE_KEY, &snapshot, STATUS_CACHE_TTL_SECS)
        .await?;

    Ok(snapshot)
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
) -> SlabResult<(CookieJar, HtmlOrJson<StatusSnapshot>)> {
    let session = ctx.auth.optional_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);

    let theme = resolve_theme(&ctx, &jar);

    let snapshot = load_or_build_snapshot(&ctx).await?;
    let brand = load_brand(&ctx).await;
    let data_script = json_script("beacon-status-data", &snapshot)?;

    let body = HtmlOrJson::negotiate(
        &headers,
        || {
            render_status_page(
                &ctx,
                &brand,
                session.as_ref(),
                flash.as_ref(),
                theme,
                &snapshot,
                data_script,
            )
        },
        || snapshot.clone(),
    );

    Ok((jar, body))
}

fn render_uptime_strip(recent: &[String]) -> Markup {
    let empty_slots = 20usize.saturating_sub(recent.len());
    maud! {
        div class="uptime-strip" aria-label="Recent check history" {
            @for _ in 0..empty_slots {
                span class="uptime-bar uptime-bar-empty" title="No check recorded" {}
            }
            @for status in recent {
                @let (cls, title) = match status.as_str() {
                    "up" => ("uptime-bar uptime-bar-up", "Operational"),
                    "degraded" => ("uptime-bar uptime-bar-degraded", "Degraded"),
                    _ => ("uptime-bar uptime-bar-down", "Outage"),
                };
                span class=(cls) title=(title) {}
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

fn render_status_page(
    ctx: &AppCtx,
    brand: &Brand,
    session: Option<&Session>,
    flash: Option<&Flash>,
    theme: Theme,
    snapshot: &StatusSnapshot,
    data_script: Markup,
) -> Markup {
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

    let up_count = snapshot
        .monitors
        .iter()
        .filter(|m| m.status == "up")
        .count();
    let total_count = snapshot.monitors.len();
    let latencies: Vec<i64> = snapshot
        .monitors
        .iter()
        .filter_map(|m| m.last_latency_ms)
        .collect();
    let avg_latency = if latencies.is_empty() {
        None
    } else {
        let sum: i64 = latencies.iter().copied().sum();
        i64::try_from(latencies.len()).ok().map(|n| sum / n)
    };

    let is_authenticated = session.is_some();

    shell_themed(
        ctx,
        brand,
        session,
        theme,
        "",
        flash,
        maud! {
            (data_script)

            @if !is_authenticated {
                (render_marketing_hero(
                    &snapshot.overall_status,
                    &snapshot.overall_label,
                    up_count,
                    total_count,
                    avg_latency,
                ))
            } @else {
                section class=(hero_cls) data-overall-status=(snapshot.overall_status) {
                    div class="bc-hero-top flex flex-wrap items-start justify-between gap-4" {
                        div class="flex items-center gap-4" {
                            span class=(emblem_cls) aria-hidden="true" {
                                @match snapshot.overall_status.as_str() {
                                    "major_outage" => {
                                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" class="h-5 w-5" {
                                            path d="M18 6 6 18" {}
                                            path d="m6 6 12 12" {}
                                        }
                                    }
                                    "degraded" => {
                                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" class="h-5 w-5" {
                                            path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z" {}
                                            path d="M12 9v4" {}
                                            path d="M12 17h.01" {}
                                        }
                                    }
                                    _ => {
                                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" class="h-5 w-5" {
                                            path d="M20 6 9 17l-5-5" {}
                                        }
                                    }
                                }
                            }
                            div class="space-y-0.5" {
                                h1 class="text-xl sm:text-2xl font-semibold tracking-[-0.025em] text-foreground" {
                                    (snapshot.overall_label)
                                }
                                p class="text-sm text-muted-foreground" { (brand.tagline) }
                            }
                        }

                        a
                            href="#probe-terminal"
                            class="status-pill pill-info hover:opacity-90 transition-opacity"
                            data-live-badge=""
                        {
                            span class="beacon-dot beacon-dot-up" aria-hidden="true" {}
                            span data-live-badge-label="" { "Live" }
                        }
                    }

                    div class="bc-metrics-bar" {
                        div class="bc-metric-cell" {
                            span class="bc-metric-label" { "Services healthy" }
                            span class="bc-metric-value" { (up_count) " / " (total_count) }
                        }
                        div class="bc-metric-cell" {
                            span class="bc-metric-label" { "Average latency" }
                            span class="bc-metric-value" {
                                @if let Some(ms) = avg_latency {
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
                    div class="flex items-center gap-2.5" {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "Monitored services" }
                        @if !is_authenticated {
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
                    div class="flex items-center gap-3" {
                        span class="text-xs font-mono text-muted-foreground" {
                            (snapshot.monitors.len())
                            @if snapshot.monitors.len() == 1 { " service" } @else { " services" }
                        }
                    }
                }

                @if snapshot.monitors.is_empty() {
                    div class="bc-panel px-6 py-10 text-center text-sm text-muted-foreground" {
                        "No services are configured yet."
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
                                    div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground shrink-0" {
                                        @if let Some(code) = monitor.last_status_code {
                                            span class="bc-meta-chip bc-compact-only" { "HTTP " (code) }
                                        }
                                        @if let Some(ms) = monitor.last_latency_ms {
                                            span class="bc-meta-chip bc-compact-only" { (ms) " ms" }
                                        }
                                        @if let Some(pct) = uptime_pct {
                                            span class="bc-detail-only text-xs font-mono font-semibold text-foreground" {
                                                (pct) "% uptime"
                                            }
                                        }
                                        a href=(crate::routes::status::visit_monitor(&monitor.slug))
                                            class="badge-outline"
                                            rel="noopener noreferrer"
                                            aria-label=(format!("Visit {}", monitor.name))
                                        {
                                            "Visit"
                                        }
                                        span class="bc-service-chevron" aria-hidden="true" {
                                            svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                                                path d="m6 9 6 6 6-6" {}
                                            }
                                        }
                                    }
                                }

                                div class="bc-service-detail space-y-3" {
                                    div {
                                        (render_uptime_strip(&monitor.recent_statuses))
                                        div class="uptime-axis" {
                                            span { "20 checks ago" }
                                            span { "Now" }
                                        }
                                    }

                                    div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground" {
                                        div class="flex flex-wrap items-center gap-1.5" {
                                            @if let Some(code) = monitor.last_status_code {
                                                span class="bc-meta-chip" { "HTTP " (code) }
                                            }
                                            @if let Some(ms) = monitor.last_latency_ms {
                                                span class="bc-meta-chip" { (ms) " ms" }
                                            }
                                            @if let Some(ref ts) = monitor.last_checked_at {
                                                span class="ml-1" {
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
                (render_marketing_bento())
            }

            (build_probe_terminal(snapshot))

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

        let html_res = app.get("/").await;
        html_res
            .assert_ok()
            .assert_contains("data-theme=\"system\"")
            .assert_contains("id=\"beacon-status-data\"")
            .assert_contains("All systems operational")
            .assert_contains("Monitor HTTP endpoints every 60 seconds.")
            .assert_contains("id=\"subscriber-email\"")
            .assert_contains("Core API")
            .assert_contains("data-sse-url=\"/stream/status\"")
            .assert_contains("id=\"probe-terminal\"")
            .assert_contains("data-service-card=\"\"")
            .assert_contains("20 checks ago");
        let anon_html = html_res.text();
        assert!(!anon_html.contains("name=\"density\""));
        let services_pos = anon_html.find("id=\"live-status\"").unwrap();
        let bento_pos = anon_html.find("How Beacon runs").unwrap();
        let terminal_pos = anon_html.find("id=\"probe-terminal\"").unwrap();
        assert!(
            services_pos < bento_pos && bento_pos < terminal_pos,
            "marketing bento should sit between monitored services and probe terminal"
        );

        // Logged-in operators see the clean status dashboard with expandable compact rows and no marketing pitch or subscribe form
        let authed_cookie = app.acting_as("usr_op", "member").await;
        let authed_res = app.get_with_cookie("/", &authed_cookie).await;
        authed_res
            .assert_ok()
            .assert_contains("All systems operational")
            .assert_contains("id=\"probe-terminal\"")
            .assert_contains("data-service-card=\"\"")
            .assert_contains("Inspect");
        let authed_html = authed_res.text();
        assert!(!authed_html.contains("name=\"density\""));
        assert!(!authed_html.contains("Monitor HTTP endpoints every 60 seconds."));
        assert!(!authed_html.contains("How Beacon runs"));
        assert!(!authed_html.contains("id=\"subscriber-email\""));

        let json_req = Request::builder()
            .method(Method::GET)
            .uri("/")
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
            .uri("/")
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
}
