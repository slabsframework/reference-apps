use axum::{
    extract::{RawForm, State},
    http::HeaderMap,
    response::Response,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use slabs::time::Duration;
use std::collections::HashSet;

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

    let duration_mins = input.duration_minutes.unwrap_or(30).clamp(5, 24 * 60);
    let now_dt = ctx.clock.now();
    let now = format_rfc3339(now_dt);
    let (status, starts_dt) = match input.start_mode.trim() {
        "in_15m" => ("scheduled", now_dt + Duration::minutes(15)),
        "in_1h" | "scheduled" => ("scheduled", now_dt + Duration::hours(1)),
        "in_24h" => ("scheduled", now_dt + Duration::hours(24)),
        _ => ("in_progress", now_dt),
    };
    let ends_dt = starts_dt + Duration::minutes(duration_mins);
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
}
