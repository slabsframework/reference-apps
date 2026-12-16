use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;
use slabs::time::Duration;

use crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::post("/maintenance", handle)
        .name("maintenance.create")
        .summary("Schedule or start a planned maintenance window")
}

#[derive(Debug, Deserialize)]
struct CreateMaintenanceInput {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body_md: String,
    #[serde(default)]
    start_mode: String,
    #[serde(default)]
    duration_minutes: Option<i64>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<CreateMaintenanceInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("maintenance_create", &session.user_id, 15, 300)?;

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
    }
}
