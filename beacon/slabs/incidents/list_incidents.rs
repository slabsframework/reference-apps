use axum::extract::State;
use axum::http::{HeaderMap, Method};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;
use std::collections::HashMap;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

use super::_composer::{incident_composer, window_defaults};
use super::_suggestions::{load_opening_update_suggestions, load_title_suggestions};
use crate::discovered_slabs::_layout::{
    format_short_timestamp, format_timestamp, load_brand, load_viewer, shell_with_seo,
    status_badge, ShellNav,
};
use crate::discovered_slabs::_seo::build_incidents_seo;

/// Resolved incidents load a few months at a time, newest first.
const MONTHS_PER_PAGE: usize = 3;

pub fn slab() -> SlabDef {
    SlabDef::get("/incidents", handle)
        .name("incidents.list")
        .summary("List ongoing incidents and maintenance, then resolved incidents by month")
        .public()
}

#[derive(Debug, Default, Deserialize)]
struct IncidentListQuery {
    /// `YYYY-MM`: show resolved incidents opened before this month.
    before: Option<String>,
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
    older_before: Option<String>,
}

struct MonthGroup<'a> {
    label: String,
    incidents: Vec<&'a IncidentRow>,
}

fn valid_month(raw: &str) -> bool {
    match raw.as_bytes() {
        [y1, y2, y3, y4, b'-', m1, m2] => {
            [y1, y2, y3, y4, m1, m2].iter().all(|c| c.is_ascii_digit())
                && matches!((m1, m2), (b'0', b'1'..=b'9') | (b'1', b'0'..=b'2'))
        }
        _ => false,
    }
}

fn month_label(month: &str) -> String {
    const NAMES: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let index = month
        .get(5..7)
        .and_then(|m| m.parse::<usize>().ok())
        .and_then(|m| m.checked_sub(1))
        .and_then(|i| NAMES.get(i));
    match (index, month.get(0..4)) {
        (Some(name), Some(year)) => format!("{name} {year}"),
        _ => month.to_string(),
    }
}

/// "under a minute", "43 minutes", "2 hours 5 minutes", "3 days".
fn human_duration(from: &str, to: &str) -> Option<String> {
    let start = OffsetDateTime::parse(from, &Rfc3339).ok()?;
    let end = OffsetDateTime::parse(to, &Rfc3339).ok()?;
    let minutes = (end - start).whole_minutes().max(0);
    Some(match minutes {
        0 => "under a minute".to_string(),
        1 => "1 minute".to_string(),
        2..=59 => format!("{minutes} minutes"),
        60..=1439 => {
            let (h, m) = (minutes / 60, minutes % 60);
            let hours = if h == 1 {
                "1 hour".to_string()
            } else {
                format!("{h} hours")
            };
            match m {
                0 => hours,
                1 => format!("{hours} 1 minute"),
                _ => format!("{hours} {m} minutes"),
            }
        }
        _ => {
            let days = minutes / 1440;
            if days == 1 {
                "1 day".to_string()
            } else {
                format!("{days} days")
            }
        }
    })
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    SlabQuery(query): SlabQuery<IncidentListQuery>,
) -> SlabResult<(CookieJar, HtmlOrJson<IncidentsPayload>)> {
    let session = ctx.auth.optional_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let before = query.before.filter(|m| valid_month(m));
    let first_page = before.is_none();
    let now = ctx.clock.now_rfc3339();

    // Happening now: only on the first page, where visitors land.
    let ongoing: Vec<IncidentRow> = if first_page {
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
        Vec::new()
    };
    let maintenances: Vec<MaintenanceRow> = if first_page {
        sqlx::query_as(
            "SELECT id, title, body_md, starts_at, ends_at, status \
             FROM maintenances \
             WHERE status IN ('scheduled', 'in_progress') \
             ORDER BY starts_at ASC, id ASC \
             LIMIT 20",
        )
        .fetch_all(ctx.db.reader())
        .await?
    } else {
        Vec::new()
    };

    // History: the next few months that have resolved incidents.
    let cutoff = before
        .as_ref()
        .map_or_else(|| "9999".to_string(), |m| format!("{m}-01"));
    let months: Vec<(String,)> = sqlx::query_as(
        "SELECT DISTINCT substr(created_at, 1, 7) AS month \
         FROM status_incidents \
         WHERE status = 'resolved' AND created_at < ? \
         ORDER BY month DESC \
         LIMIT 4",
    )
    .bind(&cutoff)
    .fetch_all(ctx.db.reader())
    .await?;
    let shown_months: Vec<String> = months
        .iter()
        .take(MONTHS_PER_PAGE)
        .map(|(m,)| m.clone())
        .collect();
    let older_before = (months.len() > MONTHS_PER_PAGE)
        .then(|| shown_months.last().cloned())
        .flatten();
    let past: Vec<IncidentRow> = match shown_months.last() {
        Some(oldest) => sqlx::query_as(
            "SELECT id, monitor_id, title, status, body_md, created_at, resolved_at, updated_at \
                 FROM status_incidents \
                 WHERE status = 'resolved' AND created_at >= ? AND created_at < ? \
                 ORDER BY created_at DESC, id DESC \
                 LIMIT 1000",
        )
        .bind(format!("{oldest}-01"))
        .bind(&cutoff)
        .fetch_all(ctx.db.reader())
        .await?,
        None => Vec::new(),
    };
    let groups: Vec<MonthGroup<'_>> = shown_months
        .iter()
        .map(|month| MonthGroup {
            label: month_label(month),
            incidents: past
                .iter()
                .filter(|inc| inc.created_at.starts_with(month.as_str()))
                .collect(),
        })
        .filter(|g| !g.incidents.is_empty())
        .collect();

    let all_monitors: Vec<(String, String)> =
        sqlx::query_as("SELECT id, name FROM monitors ORDER BY position ASC, id ASC")
            .fetch_all(ctx.db.reader())
            .await?;
    let monitor_name: HashMap<&str, &str> = all_monitors
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    let monitors: Vec<(String, String)> = if session.is_some() {
        all_monitors.clone()
    } else {
        Vec::new()
    };

    let mut services: HashMap<String, String> = HashMap::new();
    for inc in ongoing.iter().chain(past.iter()) {
        let linked: Vec<(String,)> =
            sqlx::query_as("SELECT monitor_id FROM incident_monitors WHERE incident_id = ?")
                .bind(&inc.id)
                .fetch_all(ctx.db.reader())
                .await?;
        let mut names: Vec<&str> = linked
            .iter()
            .filter_map(|(mid,)| monitor_name.get(mid.as_str()).copied())
            .collect();
        if names.is_empty() {
            if let Some(name) = inc
                .monitor_id
                .as_deref()
                .and_then(|mid| monitor_name.get(mid))
            {
                names.push(name);
            }
        }
        if !names.is_empty() {
            services.insert(inc.id.clone(), names.join(", "));
        }
    }

    // Ongoing incidents show their newest update, which is what visitors want to read.
    let mut latest_update: HashMap<String, String> = HashMap::new();
    for inc in &ongoing {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT body_md FROM incident_updates WHERE incident_id = ? ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&inc.id)
        .fetch_optional(ctx.db.reader())
        .await?;
        let body = row.map_or_else(|| inc.body_md.clone(), |(b,)| b);
        latest_update.insert(inc.id.clone(), html::markdown_to_plain_text(&body));
    }

    let mut maint_services: HashMap<String, String> = HashMap::new();
    for m in &maintenances {
        let linked: Vec<(String,)> =
            sqlx::query_as("SELECT monitor_id FROM maintenance_monitors WHERE maintenance_id = ?")
                .bind(&m.id)
                .fetch_all(ctx.db.reader())
                .await?;
        let names: Vec<&str> = linked
            .iter()
            .filter_map(|(mid,)| monitor_name.get(mid.as_str()).copied())
            .collect();
        if !names.is_empty() {
            maint_services.insert(m.id.clone(), names.join(", "));
        }
    }

    let (title_suggestions, opening_suggestions) = if session.is_some() && first_page {
        (
            load_title_suggestions(ctx.db.reader()).await?,
            load_opening_update_suggestions(ctx.db.reader()).await?,
        )
    } else {
        (Vec::new(), Vec::new())
    };

    let window = window_defaults(ctx.clock.now())?;
    let brand = load_brand(&ctx).await;
    let viewer = load_viewer(&ctx, session.as_ref()).await;
    let seo = build_incidents_seo(&ctx, &headers, &brand.site_name, !first_page);
    let older_href = older_before
        .as_ref()
        .map(|m| format!("{}?before={m}", crate::routes::incidents::list_incidents()));

    let payload = IncidentsPayload {
        incidents: ongoing.iter().chain(past.iter()).cloned().collect(),
        maintenances: maintenances.clone(),
        older_before: older_before.clone(),
    };

    let response = HtmlOrJson::negotiate(
        &headers,
        || {
            let body = maud! {
                div class="space-y-8" {
                    header class="space-y-1" {
                        h1 { "Incidents" }
                        p class="text-muted-foreground" {
                            "Outages and planned maintenance for " (brand.site_name) "."
                        }
                    }

                    @if first_page {
                        @if session.is_some() {
                            (incident_composer(&monitors, &title_suggestions, &opening_suggestions, &window))
                        }

                        section class="space-y-3" aria-labelledby="happening-now" {
                            h2 id="happening-now" { "Happening now" }
                            @if ongoing.is_empty() && maintenances.is_empty() {
                                div class="bc-panel bc-all-clear" {
                                    span class="beacon-dot beacon-dot-up" aria-hidden="true" {}
                                    p { "No ongoing incidents or maintenance." }
                                }
                            } @else {
                                div class="bc-panel bc-service-list" {
                                    @for inc in &ongoing {
                                        article class="bc-service-row bc-incident-row bc-incident-row-ongoing space-y-1.5" {
                                            div class="flex items-start justify-between gap-3" {
                                                a href=(crate::routes::incidents::show_incident(&inc.id)) class="bc-row-link font-semibold text-foreground break-words min-w-0 flex-1" {
                                                    (inc.title)
                                                }
                                                (status_badge(&inc.status))
                                            }
                                            @if let Some(update) = latest_update.get(&inc.id) {
                                                p class="text-sm text-muted-foreground line-clamp-2 max-w-[65ch]" { (update) }
                                            }
                                            p class="text-xs text-muted-foreground" {
                                                @if let Some(names) = services.get(&inc.id) {
                                                    span class="text-foreground" { (names) } " · "
                                                }
                                                "Started " (format_short_timestamp(&inc.created_at))
                                                @if let Some(elapsed) = human_duration(&inc.created_at, &now) {
                                                    " · " (elapsed) " so far"
                                                }
                                            }
                                        }
                                    }
                                    @for m in &maintenances {
                                        article id=(format!("maintenance-row-{}", m.id)) class="bc-service-row space-y-2" {
                                            div class="flex items-start justify-between gap-3" {
                                                span class="font-semibold text-foreground break-words min-w-0 flex-1" { (m.title) }
                                                span class="status-pill pill-info" {
                                                    @if m.status == "in_progress" { "Maintenance" } @else { "Scheduled" }
                                                }
                                            }
                                            @if !m.body_md.trim().is_empty() {
                                                p class="text-sm text-muted-foreground max-w-[65ch]" { (html::markdown_to_plain_text(&m.body_md)) }
                                            }
                                            div class="flex flex-col sm:flex-row sm:items-end justify-between gap-3" {
                                                p class="text-xs text-muted-foreground" {
                                                    @if let Some(names) = maint_services.get(&m.id) {
                                                        span class="text-foreground" { (names) } " · "
                                                    }
                                                    (format_timestamp(&m.starts_at)) " to " (format_timestamp(&m.ends_at))
                                                }
                                                @if let Some(ref ses) = session {
                                                    @let del_url = crate::routes::maintenance::delete_maintenance(&m.id);
                                                    @let del_headers = htmx::action_token_headers(&ctx.auth, &ses.id, &Method::DELETE, &del_url);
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
                        }
                    }

                    section class="space-y-3" aria-labelledby="past-incidents-heading" {
                        h2 id="past-incidents-heading" {
                            @if first_page { "Past incidents" } @else { "Older incidents" }
                        }
                        @if groups.is_empty() {
                            div class="bc-panel px-6 py-8 text-center text-sm text-muted-foreground" {
                                @if first_page { "No incidents yet." } @else { "No older incidents." }
                            }
                        }
                        div id="past-incidents" class="space-y-6" {
                            @for group in &groups {
                                section class="space-y-2" {
                                    h3 class="bc-month-heading" {
                                        (group.label)
                                        span class="text-muted-foreground font-normal" {
                                            " · " (group.incidents.len())
                                            @if group.incidents.len() == 1 { " incident" } @else { " incidents" }
                                        }
                                    }
                                    div class="bc-panel bc-service-list" {
                                        @for inc in &group.incidents {
                                            article class="bc-service-row bc-incident-row bc-incident-line" {
                                                div class="min-w-0 flex-1" {
                                                    a href=(crate::routes::incidents::show_incident(&inc.id)) class="bc-row-link font-medium text-foreground break-words" {
                                                        (inc.title)
                                                    }
                                                    @if let Some(names) = services.get(&inc.id) {
                                                        p class="text-xs text-muted-foreground truncate" { (names) }
                                                    }
                                                }
                                                p class="bc-incident-meta" {
                                                    @if let Some(lasted) = inc.resolved_at.as_deref().and_then(|r| human_duration(&inc.created_at, r)) {
                                                        span { (lasted) }
                                                    }
                                                    (format_short_timestamp(&inc.created_at))
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            @if let Some(ref href) = older_href {
                                a
                                    href=(href)
                                    class="btn-outline w-full"
                                    hx-get=(href)
                                    hx-select="#past-incidents > *"
                                    hx-target="this"
                                    hx-swap="outerHTML"
                                { "Show older incidents" }
                            }
                        }
                    }
                }
            };

            shell_with_seo(
                &ctx,
                &brand,
                &ShellNav::new(session.as_ref(), crate::routes::incidents::list_incidents())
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
    async fn insert_incident(
        app: &slabs::test::TestApp,
        id: &str,
        title: &str,
        created_at: &str,
        resolved_at: Option<&str>,
    ) {
        sqlx::query(
            "INSERT INTO status_incidents \
             (id, title, slug, status, body_md, fingerprint, created_by, created_at, updated_at, resolved_at) \
             VALUES (?, ?, ?, ?, 'Automated monitoring detected failures.', ?, 'system', ?, ?, ?)",
        )
        .bind(id)
        .bind(title)
        .bind(id)
        .bind(if resolved_at.is_some() { "resolved" } else { "down" })
        .bind(id)
        .bind(created_at)
        .bind(resolved_at.unwrap_or(created_at))
        .bind(resolved_at)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn lists_incidents_publicly_and_shows_composer_when_signed_in() {
        let app = crate::test_app().await;
        app.get("/incidents")
            .await
            .assert_ok()
            .assert_contains("No ongoing incidents or maintenance.")
            .assert_contains("No incidents yet.");

        let cookie = app.acting_as("usr_1", "member").await;
        app.get_with_cookie("/incidents", &cookie)
            .await
            .assert_ok()
            .assert_contains("Post an incident")
            .assert_contains("Schedule maintenance")
            .assert_contains(r#"commandfor="new-incident-dialog" command="show-modal""#)
            .assert_contains(r#"<dialog id="new-incident-dialog""#)
            .assert_contains(r#"<dialog id="new-maintenance-dialog""#);
    }

    #[tokio::test]
    async fn pins_ongoing_incidents_with_their_latest_update() {
        let app = crate::test_app().await;
        insert_incident(
            &app,
            "inc_now",
            "Checkout is down",
            "2026-12-20T10:00:00Z",
            None,
        )
        .await;
        sqlx::query(
            "INSERT INTO incident_updates (id, incident_id, status, body_md, created_at) \
             VALUES ('upd_1', 'inc_now', 'down', 'Rolled back the deploy. Watching error rates.', '2026-12-20T10:30:00Z')",
        )
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let html = app.get("/incidents").await.assert_ok().text();
        let now = html.find("Happening now").unwrap();
        let past = html.find("Past incidents").unwrap();
        let row = html.find("Checkout is down").unwrap();
        assert!(
            now < row && row < past,
            "ongoing incident belongs under Happening now"
        );
        assert!(html.contains("Rolled back the deploy. Watching error rates."));
        assert!(!html.contains("Automated monitoring detected failures."));
    }

    #[tokio::test]
    async fn groups_resolved_incidents_by_month_and_pages_older_months() {
        let app = crate::test_app().await;
        for (id, month) in [
            ("inc_a", "12"),
            ("inc_b", "11"),
            ("inc_c", "10"),
            ("inc_d", "09"),
        ] {
            insert_incident(
                &app,
                id,
                &format!("Outage {id}"),
                &format!("2026-{month}-06T21:23:00Z"),
                Some(&format!("2026-{month}-06T22:06:00Z")),
            )
            .await;
        }
        insert_incident(
            &app,
            "inc_a2",
            "Outage inc_a2",
            "2026-12-01T08:00:00Z",
            Some("2026-12-01T10:05:00Z"),
        )
        .await;

        let html = app.get("/incidents").await.assert_ok().text();
        assert!(html.contains("December 2026"));
        assert!(html.contains(" · 2 incidents"));
        assert!(html.contains("October 2026"));
        assert!(!html.contains("September 2026"));
        assert!(html.contains("43 minutes"));
        assert!(html.contains("2 hours 5 minutes"));
        assert!(html.contains(r#"href="/incidents?before=2026-10""#));

        let older = app
            .get("/incidents?before=2026-10")
            .await
            .assert_ok()
            .text();
        assert!(older.contains("September 2026"));
        assert!(older.contains("Outage inc_d"));
        assert!(!older.contains("Outage inc_c"));
        assert!(!older.contains("Happening now"));
        assert!(!older.contains("Show older incidents"));
    }
}
