use axum::{
    extract::{RawForm, State},
    http::HeaderMap,
    response::Response,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use slabs::time::Duration;
use std::collections::HashSet;
use time::{
    format_description::well_known::Rfc3339, macros::format_description, OffsetDateTime,
    PrimitiveDateTime,
};

use crate::discovered_slabs::_limits::{parse_urlencoded_pairs, STATUS_SUMMARY_CACHE_KEY};

pub fn slab() -> SlabDef {
    SlabDef::post("/maintenance", handle)
        .name("maintenance.create")
        .summary("Schedule or start a global or service-scoped maintenance window")
}

#[derive(Debug, Default)]
struct CreateMaintenanceInput {
    title: String,
    body_md: String,
    start_mode: String,
    duration_minutes: Option<i64>,
    /// Browser-local `YYYY-MM-DDTHH:MM` from the date pickers.
    starts_at_local: String,
    ends_at_local: String,
    /// The same moments converted to UTC by the browser, when JavaScript runs.
    starts_at_utc: String,
    ends_at_utc: String,
    monitor_ids: Vec<String>,
}

fn parse_input(raw: &str) -> CreateMaintenanceInput {
    let mut input = CreateMaintenanceInput::default();
    let mut seen = HashSet::new();
    for (k, v) in parse_urlencoded_pairs(raw) {
        match k.as_str() {
            "title" => input.title = v,
            "body_md" => input.body_md = v,
            "start_mode" => input.start_mode = v,
            "duration_minutes" => input.duration_minutes = v.trim().parse::<i64>().ok(),
            "starts_at" => input.starts_at_local = v,
            "ends_at" => input.ends_at_local = v,
            "starts_at_utc" => input.starts_at_utc = v,
            "ends_at_utc" => input.ends_at_utc = v,
            "monitor_id" | "monitor_ids" => {
                let trimmed = v.trim();
                if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                    input.monitor_ids.push(trimmed.to_string());
                }
            }
            _ => {}
        }
    }
    input
}

/// Longest window one maintenance can cover, and how far ahead it can be booked.
const MAX_WINDOW_DAYS: i64 = 7;
const MAX_LEAD_DAYS: i64 = 365;

/// Prefer the browser's UTC conversion. API clients may send RFC 3339 directly, and
/// without JavaScript a bare picker value is read as UTC.
fn parse_form_time(utc: &str, local: &str) -> Option<OffsetDateTime> {
    if let Ok(dt) = OffsetDateTime::parse(utc.trim(), &Rfc3339) {
        return Some(dt);
    }
    let local = local.trim();
    if let Ok(dt) = OffsetDateTime::parse(local, &Rfc3339) {
        return Some(dt);
    }
    PrimitiveDateTime::parse(
        local,
        format_description!("[year]-[month]-[day]T[hour]:[minute]"),
    )
    .or_else(|_| {
        PrimitiveDateTime::parse(
            local,
            format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]"),
        )
    })
    .ok()
    .map(PrimitiveDateTime::assume_utc)
}

/// Turn the form into a window, or the sentence to show when it does not add up.
fn plan_window(
    input: &CreateMaintenanceInput,
    now: OffsetDateTime,
) -> Result<(&'static str, OffsetDateTime, OffsetDateTime), &'static str> {
    let picked_start = parse_form_time(&input.starts_at_utc, &input.starts_at_local);
    let picked_end = parse_form_time(&input.ends_at_utc, &input.ends_at_local);
    let (start, end) = match (picked_start, picked_end) {
        (Some(start), Some(end)) => (start, end),
        (None, None) if input.starts_at_local.trim().is_empty() => {
            // Older clients send a preset start and a duration.
            let duration =
                Duration::minutes(input.duration_minutes.unwrap_or(30).clamp(5, 24 * 60));
            let start = match input.start_mode.trim() {
                "in_15m" => now + Duration::minutes(15),
                "in_1h" | "scheduled" => now + Duration::hours(1),
                "in_24h" => now + Duration::hours(24),
                _ => now,
            };
            (start, start + duration)
        }
        _ => return Err("Pick a start and an end time."),
    };
    if end <= start {
        return Err("Pick an end time after the start.");
    }
    if end <= now {
        return Err("That window has already ended. Pick an end time in the future.");
    }
    // A start at or before now begins the window right away.
    let (status, start) = if start <= now {
        ("in_progress", now)
    } else {
        ("scheduled", start)
    };
    if end - start > Duration::days(MAX_WINDOW_DAYS) {
        return Err("Keep a maintenance window to 7 days or less.");
    }
    if start - now > Duration::days(MAX_LEAD_DAYS) {
        return Err("Schedule maintenance within the next year.");
    }
    Ok((status, start, end))
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    RawForm(raw_form): RawForm,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("maintenance_create", &session.user_id, 15, 300)?;

    let body_str = String::from_utf8_lossy(&raw_form);
    let input = parse_input(&body_str);

    let title = input.title.trim();
    let body_md = input.body_md.trim();
    let mut v = Validate::new();
    v.min_len("title", title, 2)
        .max_len("title", title, 160)
        .max_len("body_md", body_md, 2_000);
    if let Err(err) = v.finish() {
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::incidents::list_incidents(),
                &Flash::error("Enter a title for the maintenance window."),
            ));
        }
        return Err(err);
    }

    let now_dt = ctx.clock.now();
    let now = format_rfc3339(now_dt);
    let (status, starts_dt, ends_dt) = match plan_window(&input, now_dt) {
        Ok(window) => window,
        Err(message) => {
            if htmx::wants_html(&headers) {
                return Ok(htmx::flash_redirect(
                    &ctx.auth,
                    &headers,
                    jar,
                    crate::routes::incidents::list_incidents(),
                    &Flash::error(message),
                ));
            }
            return Err(SlabError::bad_request(message));
        }
    };
    let starts_at = format_rfc3339(starts_dt);
    let ends_at = format_rfc3339(ends_dt);
    let maint_id = id::new("mnt");

    let mut valid_monitor_ids = Vec::with_capacity(input.monitor_ids.len());
    for candidate in &input.monitor_ids {
        let found: Option<(String,)> = sqlx::query_as("SELECT id FROM monitors WHERE id = ?")
            .bind(candidate)
            .fetch_optional(ctx.db.reader())
            .await?;
        if let Some((id,)) = found {
            valid_monitor_ids.push(id);
        }
    }

    let mut tx = ctx.db.begin().await?;
    sqlx::query(
        "INSERT INTO maintenances (id, title, body_md, starts_at, ends_at, status, created_by, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&maint_id)
    .bind(title)
    .bind(body_md)
    .bind(&starts_at)
    .bind(&ends_at)
    .bind(status)
    .bind(&session.user_id)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    for mid in &valid_monitor_ids {
        sqlx::query(
            "INSERT OR IGNORE INTO maintenance_monitors (maintenance_id, monitor_id) VALUES (?, ?)",
        )
        .bind(&maint_id)
        .bind(mid)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    let msg = if status == "in_progress" {
        "Maintenance started. Automated outage alerts are paused while it runs."
    } else {
        "Maintenance window scheduled."
    };
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::incidents::list_incidents(),
        &Flash::success(msg),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn starts_maintenance_window_and_invalidates_cache() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        app.post_plain_form_with_cookie(
            "/maintenance",
            &cookie,
            "title=Database+upgrade&body_md=5+minute+pause&start_mode=now&duration_minutes=30",
        )
        .await
        .assert_redirect("/incidents");

        let (status,): (String,) =
            sqlx::query_as("SELECT status FROM maintenances WHERE title = 'Database upgrade'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(status, "in_progress");

        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, position, status, enabled, created_by, created_at, updated_at) \
             VALUES ('mon_scoped', 'Staging API', 'staging-api', 'https://staging.example.com', 10.0, 'up', 1, 'usr_1', ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.post_plain_form_with_cookie(
            "/maintenance",
            &cookie,
            "title=Staging+migration&start_mode=in_15m&duration_minutes=30&monitor_ids=mon_scoped",
        )
        .await
        .assert_redirect("/incidents");

        let (scoped_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM maintenance_monitors WHERE monitor_id = 'mon_scoped'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(scoped_count, 1);
    }

    async fn window(app: &slabs::test::TestApp, title: &str) -> (String, String, String) {
        sqlx::query_as("SELECT status, starts_at, ends_at FROM maintenances WHERE title = ?")
            .bind(title)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn schedules_a_window_from_the_date_pickers() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let now = app.ctx.clock.now();
        let fmt = |d: time::OffsetDateTime| {
            d.format(&time::format_description::well_known::Rfc3339)
                .unwrap()
        };
        let start = fmt(now + time::Duration::days(2));
        let end = fmt(now + time::Duration::days(2) + time::Duration::hours(3));

        let form = format!(
            "title=Disk+swap&starts_at=x&ends_at=x&starts_at_utc={}&ends_at_utc={}",
            start.replace(':', "%3A").replace('+', "%2B"),
            end.replace(':', "%3A").replace('+', "%2B"),
        );
        app.post_plain_form_with_cookie("/maintenance", &cookie, &form)
            .await
            .assert_redirect("/incidents");
        let (status, starts_at, ends_at) = window(&app, "Disk swap").await;
        assert_eq!(status, "scheduled");
        assert_eq!(&starts_at[..16], &start[..16]);
        assert_eq!(&ends_at[..16], &end[..16]);
    }

    #[tokio::test]
    async fn reads_picker_values_as_utc_without_javascript_and_starts_past_times_now() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        app.post_plain_form_with_cookie(
            "/maintenance",
            &cookie,
            "title=Hotfix&starts_at=2000-01-01T00%3A00&ends_at=2999-01-01T00%3A00",
        )
        .await
        .assert_status(axum::http::StatusCode::BAD_REQUEST)
        .assert_contains("7 days or less");
        // Past start begins right away; 999 years is over the 7 day limit, so nothing saved.
        let saved: Option<(String,)> =
            sqlx::query_as("SELECT status FROM maintenances WHERE title = 'Hotfix'")
                .fetch_optional(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(saved.is_none());

        let today = app.ctx.clock.now();
        let end = (today + time::Duration::hours(1))
            .format(time::macros::format_description!(
                "[year]-[month]-[day]T[hour]:[minute]"
            ))
            .unwrap()
            .replace(':', "%3A");
        app.post_plain_form_with_cookie(
            "/maintenance",
            &cookie,
            &format!("title=Hotfix&starts_at=2000-01-01T00%3A00&ends_at={end}"),
        )
        .await
        .assert_redirect("/incidents");
        let (status, _, _) = window(&app, "Hotfix").await;
        assert_eq!(status, "in_progress");
    }

    #[tokio::test]
    async fn rejects_an_end_before_the_start() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        app.post_plain_form_with_cookie(
            "/maintenance",
            &cookie,
            "title=Backwards&starts_at=2999-01-02T10%3A00&ends_at=2999-01-02T09%3A00",
        )
        .await
        .assert_status(axum::http::StatusCode::BAD_REQUEST)
        .assert_contains("end time after the start");
        let saved: Option<(String,)> =
            sqlx::query_as("SELECT status FROM maintenances WHERE title = 'Backwards'")
                .fetch_optional(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(saved.is_none());
    }
}
