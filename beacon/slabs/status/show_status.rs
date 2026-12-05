use axum::{extract::State, http::HeaderMap};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{load_brand, shell, status_badge, Brand};

const STATUS_CACHE_KEY: &str = "beacon:status_summary";
const STATUS_CACHE_TTL_SECS: i64 = 15;
const PREFS_COOKIE_NAME: &str = "beacon_prefs";

pub fn slab() -> SlabDef {
    SlabDef::get("/", handle)
        .name("status.show_status")
        .summary("Render the public status page or JSON status snapshot")
        .public()
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct MonitorSummary {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub url: String,
    pub status: String,
    pub last_status_code: Option<i64>,
    pub last_latency_ms: Option<i64>,
    pub last_checked_at: Option<String>,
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

    let monitors: Vec<MonitorSummary> = sqlx::query_as(
        "SELECT id, name, slug, url, status, last_status_code, last_latency_ms, last_checked_at
         FROM monitors
         WHERE enabled = 1
         ORDER BY position ASC, id ASC",
    )
    .fetch_all(ctx.db.reader())
    .await?;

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
                &density,
                &snapshot,
                data_script,
            )
        },
        || snapshot.clone(),
    );

    Ok((jar, body))
}

fn render_status_page(
    ctx: &AppCtx,
    brand: &Brand,
    session: Option<&Session>,
    flash: Option<&Flash>,
    density: &str,
    snapshot: &StatusSnapshot,
    data_script: Markup,
) -> Markup {
    let hero_variant = match snapshot.overall_status.as_str() {
        "major_outage" => Some("destructive"),
        _ => None,
    };

    shell(
        ctx,
        brand,
        session,
        "",
        flash,
        maud! {
            (data_script)

            section class="card" data-overall-status=(snapshot.overall_status) {
                header class="flex flex-wrap items-center justify-between gap-4" {
                    div class="space-y-1" {
                        h1 class="text-2xl font-bold tracking-tight" { (snapshot.overall_label) }
                        p class="text-sm text-muted-foreground" { (brand.tagline) }
                    }
                    div class="flex items-center gap-2"
                        hx-ext="sse"
                        sse-connect=(crate::routes::realtime::status_sse())
                    {
                        span class="badge" data-variant=[hero_variant] sse-swap="status_update" {
                            "Live"
                        }
                    }
                }
                footer class="flex flex-wrap items-center justify-between gap-3 text-xs text-muted-foreground" {
                    span { "Updated " (snapshot.generated_at) }
                    form method="post" action=(crate::routes::status::set_prefs()) class="flex items-center gap-1.5" {
                        span class="mr-1" { "View:" }
                        button
                            type="submit"
                            name="density"
                            value="detailed"
                            class=(if density == "detailed" { "btn-primary btn-sm" } else { "btn-outline btn-sm" })
                        {
                            "Detailed"
                        }
                        button
                            type="submit"
                            name="density"
                            value="compact"
                            class=(if density == "compact" { "btn-primary btn-sm" } else { "btn-outline btn-sm" })
                        {
                            "Compact"
                        }
                    }
                }
            }

            section class="space-y-3" data-density=(density) {
                div class="flex items-center justify-between" {
                    h2 class="text-lg font-semibold" { "Monitored Services" }
                    span class="text-xs text-muted-foreground" {
                        (snapshot.monitors.len()) " service(s)"
                    }
                }

                @if snapshot.monitors.is_empty() {
                    div class="card" {
                        section class="text-sm text-muted-foreground" {
                            "No services are currently published on this status page."
                        }
                    }
                } @else if density == "compact" {
                    div class="card divide-y divide-border" {
                        @for monitor in &snapshot.monitors {
                            div class="py-2.5 px-4 flex flex-wrap items-center justify-between gap-2 text-sm" {
                                div class="flex items-center gap-2.5 min-w-0" {
                                    (status_badge(&monitor.status))
                                    span class="font-medium truncate" { (monitor.name) }
                                }
                                div class="flex items-center gap-3 text-xs text-muted-foreground" {
                                    @if let Some(ms) = monitor.last_latency_ms {
                                        span { (ms) " ms" }
                                    }
                                    a href=(crate::routes::status::visit_monitor(&monitor.slug))
                                        class="underline hover:text-foreground"
                                        rel="noopener noreferrer"
                                    {
                                        "Visit"
                                    }
                                }
                            }
                        }
                    }
                } @else {
                    div class="grid gap-3 sm:grid-cols-2" {
                        @for monitor in &snapshot.monitors {
                            article class="card" {
                                header class="flex items-start justify-between gap-3" {
                                    div class="min-w-0" {
                                        h3 class="font-semibold truncate" { (monitor.name) }
                                        p class="text-xs text-muted-foreground truncate" { (monitor.url) }
                                    }
                                    (status_badge(&monitor.status))
                                }
                                section class="flex flex-wrap items-center gap-4 text-xs text-muted-foreground" {
                                    @if let Some(code) = monitor.last_status_code {
                                        span { "HTTP " (code) }
                                    }
                                    @if let Some(ms) = monitor.last_latency_ms {
                                        span { "Latency " (ms) " ms" }
                                    }
                                    @if let Some(ref ts) = monitor.last_checked_at {
                                        span { "Checked " (ts) }
                                    }
                                }
                                footer class="flex items-center justify-between gap-2 text-xs" {
                                    a href=(crate::routes::status::visit_monitor(&monitor.slug))
                                        class="underline text-muted-foreground hover:text-foreground"
                                        rel="noopener noreferrer"
                                    {
                                        "Visit service"
                                    }
                                    @if session.is_some() {
                                        a href=(crate::routes::monitors::show_monitor(&monitor.id))
                                            class="underline text-muted-foreground hover:text-foreground"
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

            section class="space-y-3" {
                div class="flex items-center justify-between" {
                    h2 class="text-lg font-semibold" { "Active Incidents" }
                    a href=(crate::routes::incidents::list_incidents()) class="text-xs underline text-muted-foreground hover:text-foreground" {
                        "Incident history"
                    }
                }

                @if snapshot.active_incidents.is_empty() {
                    div class="card" {
                        section class="text-sm text-muted-foreground" {
                            "No active incidents reported."
                        }
                    }
                } @else {
                    div class="space-y-3" {
                        @for inc in &snapshot.active_incidents {
                            article class="card" {
                                header class="flex flex-wrap items-center justify-between gap-2" {
                                    a href=(crate::routes::incidents::show_incident(&inc.id))
                                        class="font-semibold hover:underline"
                                    {
                                        (inc.title)
                                    }
                                    div class="flex items-center gap-2" {
                                        span class="badge" data-variant="outline" { (inc.severity) }
                                        (status_badge(&inc.status))
                                    }
                                }
                                footer class="text-xs text-muted-foreground" {
                                    "Opened " (inc.created_at)
                                }
                            }
                        }
                    }
                }
            }

            section class="card" {
                header {
                    h2 class="text-base font-semibold" { "Subscribe to incident updates" }
                    p class="text-xs text-muted-foreground" {
                        "Receive email alerts whenever a service status changes or an incident is posted."
                    }
                }
                section {
                    form method="post" action=(crate::routes::subscribers::subscribe()) class="flex flex-wrap items-center gap-2" {
                        label for="subscriber-email" class="sr-only" { "Email address" }
                        input
                            id="subscriber-email"
                            type="email"
                            name="email"
                            required
                            placeholder="you@example.com"
                            class="input flex-1 min-w-[220px]";
                        button type="submit" class="btn-primary" { "Subscribe" }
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
            .assert_contains("sse-connect=\"/stream/status\"")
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
