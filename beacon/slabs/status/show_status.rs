use axum::{extract::State, http::HeaderMap};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    format_timestamp, load_brand, render_probe_terminal, resolve_theme, severity_badge,
    shell_themed, status_accent_class, status_badge, Brand, SeedProbe,
};

const STATUS_CACHE_KEY: &str = "beacon:status_summary";
const STATUS_CACHE_TTL_SECS: i64 = 15;
const PREFS_COOKIE_NAME: &str = "beacon_prefs";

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
        ("major_outage".to_string(), "Major Outage".to_string())
    } else if has_degraded {
        ("degraded".to_string(), "Degraded Performance".to_string())
    } else {
        (
            "operational".to_string(),
            "All Systems Operational".to_string(),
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

    let density = ctx
        .auth
        .verify_cookie(&jar, PREFS_COOKIE_NAME)
        .filter(|val| val == "compact" || val == "detailed")
        .unwrap_or_else(|| "detailed".to_string());
    let theme = resolve_theme(&ctx, &jar);

    let snapshot = load_or_build_snapshot(&ctx).await?;
    let brand = load_brand(&ctx).await;
    let data_script = json_script("beacon-status-data", &snapshot)?;

    let prefs = PagePrefs {
        density: &density,
        theme,
    };

    let body = HtmlOrJson::negotiate(
        &headers,
        || {
            render_status_page(
                &ctx,
                &brand,
                session.as_ref(),
                flash.as_ref(),
                prefs,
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

#[derive(Clone, Copy)]
struct PagePrefs<'a> {
    density: &'a str,
    theme: Theme,
}

fn render_status_page(
    ctx: &AppCtx,
    brand: &Brand,
    session: Option<&Session>,
    flash: Option<&Flash>,
    prefs: PagePrefs<'_>,
    snapshot: &StatusSnapshot,
    data_script: Markup,
) -> Markup {
    let density = prefs.density;
    let theme = prefs.theme;
    let (hero_cls, hero_dot_cls) = match snapshot.overall_status.as_str() {
        "major_outage" => (
            "card hero-outage",
            "beacon-dot beacon-dot-lg beacon-dot-down",
        ),
        "degraded" => (
            "card hero-degraded",
            "beacon-dot beacon-dot-lg beacon-dot-degraded",
        ),
        _ => (
            "card hero-operational",
            "beacon-dot beacon-dot-lg beacon-dot-up",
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

    shell_themed(
        ctx,
        brand,
        session,
        theme,
        "",
        flash,
        maud! {
            (data_script)

            section class=(hero_cls) data-overall-status=(snapshot.overall_status) {
                header class="flex flex-wrap items-start justify-between gap-4" {
                    div class="flex items-start gap-3.5" {
                        span class="mt-2" {
                            span class=(hero_dot_cls) aria-hidden="true" {}
                        }
                        div class="space-y-1" {
                            h1 class="text-2xl sm:text-3xl font-bold tracking-tight" { (snapshot.overall_label) }
                            p class="text-sm text-muted-foreground" { (brand.tagline) }
                        }
                    }
                    div class="flex items-center gap-2" {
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

                section class="grid grid-cols-1 sm:grid-cols-3 gap-3" {
                    div class="rounded-lg border border-border bg-background/70 px-3.5 py-2.5 flex items-center justify-between" {
                        span class="text-xs text-muted-foreground" { "Services healthy" }
                        span class="font-mono text-sm font-semibold" { (up_count) " / " (total_count) }
                    }
                    div class="rounded-lg border border-border bg-background/70 px-3.5 py-2.5 flex items-center justify-between" {
                        span class="text-xs text-muted-foreground" { "Avg latency" }
                        span class="font-mono text-sm font-semibold" {
                            @if let Some(ms) = avg_latency {
                                (ms) " ms"
                            } @else {
                                "—"
                            }
                        }
                    }
                    div class="rounded-lg border border-border bg-background/70 px-3.5 py-2.5 flex items-center justify-between" {
                        span class="text-xs text-muted-foreground" { "Active incidents" }
                        span class="font-mono text-sm font-semibold" { (snapshot.active_incidents.len()) }
                    }
                }

                footer class="flex flex-wrap items-center justify-between gap-3 text-xs text-muted-foreground" {
                    span {
                        "Updated "
                        (format_timestamp(&snapshot.generated_at))
                    }
                    form method="post" action=(crate::routes::status::set_prefs()) class="flex items-center gap-1.5" {
                        span class="mr-1" { "View:" }
                        button
                            type="submit"
                            name="density"
                            value="detailed"
                            class=(if density == "detailed" { "badge cursor-pointer" } else { "badge-outline cursor-pointer hover:bg-accent" })
                        {
                            "Detailed"
                        }
                        button
                            type="submit"
                            name="density"
                            value="compact"
                            class=(if density == "compact" { "badge cursor-pointer" } else { "badge-outline cursor-pointer hover:bg-accent" })
                        {
                            "Compact"
                        }
                    }
                }
            }

            section class="space-y-3" data-density=(density) {
                div class="flex items-center justify-between" {
                    h2 class="text-lg font-semibold tracking-tight" { "Monitored Services" }
                    span class="status-pill pill-pending font-mono" {
                        (snapshot.monitors.len())
                        @if snapshot.monitors.len() == 1 { " service" } @else { " services" }
                    }
                }

                @if snapshot.monitors.is_empty() {
                    div class="card accent-slate" {
                        section class="text-sm text-muted-foreground py-4 text-center" {
                            "No services are currently published on this status page."
                        }
                    }
                } @else if density == "compact" {
                    div class="card accent-emerald divide-y divide-border" {
                        @for monitor in &snapshot.monitors {
                            div class="py-3 px-4 flex flex-wrap items-center justify-between gap-2 text-sm hover:bg-accent/40 transition-colors" {
                                div class="flex items-center gap-2.5 min-w-0" {
                                    (status_badge(&monitor.status))
                                    span class="font-semibold truncate" { (monitor.name) }
                                }
                                div class="flex items-center gap-3 text-xs text-muted-foreground" {
                                    @if let Some(code) = monitor.last_status_code {
                                        span class="badge-outline font-mono" { "HTTP " (code) }
                                    }
                                    @if let Some(ms) = monitor.last_latency_ms {
                                        span class="font-mono font-medium text-foreground" { (ms) " ms" }
                                    }
                                    a href=(crate::routes::status::visit_monitor(&monitor.slug))
                                        class="badge-outline hover:bg-accent"
                                        rel="noopener noreferrer"
                                    {
                                        "Visit ↗"
                                    }
                                }
                            }
                        }
                    }
                } @else {
                    div class="grid gap-4 sm:grid-cols-2" {
                        @for monitor in &snapshot.monitors {
                            @let card_cls = format!("card beacon-card {}", status_accent_class(&monitor.status));
                            @let uptime_pct = if monitor.recent_statuses.is_empty() {
                                None
                            } else {
                                let ok = monitor.recent_statuses.iter().filter(|s| s.as_str() == "up").count();
                                Some((ok * 100) / monitor.recent_statuses.len())
                            };
                            article class=(card_cls) {
                                header class="flex items-start justify-between gap-3" {
                                    div class="min-w-0 space-y-0.5" {
                                        h3 class="text-base font-semibold tracking-tight truncate" { (monitor.name) }
                                        p class="text-xs font-mono text-muted-foreground truncate" { (monitor.url) }
                                    }
                                    (status_badge(&monitor.status))
                                }
                                section class="space-y-3" {
                                    (render_uptime_strip(&monitor.recent_statuses))
                                    div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground" {
                                        div class="flex flex-wrap items-center gap-1.5" {
                                            @if let Some(code) = monitor.last_status_code {
                                                span class="badge-outline font-mono" { "HTTP " (code) }
                                            }
                                            @if let Some(ms) = monitor.last_latency_ms {
                                                span class="badge-outline font-mono" { (ms) " ms" }
                                            }
                                            @if let Some(pct) = uptime_pct {
                                                span class="status-pill pill-up font-mono" { (pct) "% up" }
                                            }
                                        }
                                        @if let Some(ref ts) = monitor.last_checked_at {
                                            span class="text-[11px]" {
                                                "Checked "
                                                (format_timestamp(ts))
                                            }
                                        }
                                    }
                                }
                                footer class="flex items-center justify-between gap-2 text-xs" {
                                    a href=(crate::routes::status::visit_monitor(&monitor.slug))
                                        class="badge-outline hover:bg-accent"
                                        rel="noopener noreferrer"
                                        aria-label=(format!("Visit {}", monitor.name))
                                    {
                                        "Visit service ↗"
                                    }
                                    @if session.is_some() {
                                        a href=(crate::routes::monitors::show_monitor(&monitor.id))
                                            class="badge-outline hover:bg-accent"
                                            aria-label=(format!("Inspect {}", monitor.name))
                                        {
                                            "Inspect →"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            (build_probe_terminal(snapshot))

            section class="space-y-3" {
                div class="flex items-center justify-between" {
                    h2 class="text-lg font-semibold tracking-tight" { "Active Incidents" }
                    a href=(crate::routes::incidents::list_incidents()) class="badge-outline hover:bg-accent" {
                        "Incident history →"
                    }
                }

                @if snapshot.active_incidents.is_empty() {
                    div class="card accent-emerald" {
                        section class="flex items-center gap-3 text-sm text-muted-foreground" {
                            span class="beacon-dot beacon-dot-up" aria-hidden="true" {}
                            span { "All clear — no active incidents reported." }
                        }
                    }
                } @else {
                    div class="space-y-3" {
                        @for inc in &snapshot.active_incidents {
                            @let inc_cls = format!("card beacon-card {}", status_accent_class(&inc.status));
                            article class=(inc_cls) {
                                header class="flex flex-wrap items-center justify-between gap-2" {
                                    a href=(crate::routes::incidents::show_incident(&inc.id))
                                        class="font-semibold hover:underline"
                                    {
                                        (inc.title)
                                    }
                                    div class="flex items-center gap-2" {
                                        (severity_badge(&inc.severity))
                                        (status_badge(&inc.status))
                                    }
                                }
                                footer class="text-xs text-muted-foreground" {
                                    "Opened "
                                    (format_timestamp(&inc.created_at))
                                }
                            }
                        }
                    }
                }
            }

            section class="card accent-violet" {
                header {
                    h2 class="text-base font-semibold tracking-tight" { "Subscribe to incident updates" }
                    p class="text-xs text-muted-foreground" {
                        "Get instant email notifications whenever a service degrades or an incident is posted."
                    }
                }
                section {
                    form method="post" action=(crate::routes::subscribers::subscribe()) class="flex flex-wrap items-center gap-2" {
                        label for="subscriber-email" class="sr-only" { "Email address" }
                        input
                            id="subscriber-email"
                            type="email"
                            name="email"
                            autocomplete="email"
                            spellcheck="false"
                            required
                            placeholder="you@example.com"
                            class="input flex-1 min-w-[220px]";
                        button type="submit" class="btn" { "Subscribe" }
                    }
                }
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
            .assert_contains("All Systems Operational")
            .assert_contains("Core API")
            .assert_contains("data-sse-url=\"/stream/status\"")
            .assert_contains("id=\"probe-terminal\"")
            .assert_contains("data-density=\"detailed\"");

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
    async fn signed_preference_cookie_switches_density_and_rejects_tampering() {
        let app = crate::test_app().await;
        let _mon_id = seed_monitor(&app, "up").await;

        let cookie = app
            .ctx
            .auth
            .sign_cookie(
                PREFS_COOKIE_NAME,
                "compact",
                std::time::Duration::from_secs(3600),
            )
            .unwrap();
        let cookie_hdr = format!("{}={}", cookie.name(), cookie.value());

        app.get_with_cookie("/", &cookie_hdr)
            .await
            .assert_ok()
            .assert_contains("data-density=\"compact\"");

        app.get_with_cookie("/", "beacon_prefs=compact.tampered_sig")
            .await
            .assert_ok()
            .assert_contains("data-density=\"detailed\"");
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
