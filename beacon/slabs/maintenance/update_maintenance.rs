use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;
use slabs::time::{format_description::well_known::Rfc3339, Duration, OffsetDateTime};

use crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::post("/maintenance/{maintenance_id}/status", handle)
        .name("maintenance.update")
        .summary("Start or complete a maintenance window")
}

#[derive(Debug, Deserialize)]
struct UpdateMaintenanceInput {
    #[serde(default)]
    status: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    Path(maintenance_id): Path<String>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<UpdateMaintenanceInput>,
) -> SlabResult<Response> {
    let _session = ctx.auth.require_session(&jar).await?;
    let next_status = match input.status.trim() {
        "in_progress" => "in_progress",
        "completed" => "completed",
        _ => {
            return Err(SlabError::validation(
                "status",
                "must be in_progress or completed",
            ));
        }
    };

    let now_dt = ctx.clock.now();
    let now = format_rfc3339(now_dt);
    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: single-tenant flat team where all teammates manage maintenance windows
    let existing: Option<(String, String, String)> =
        sqlx::query_as("SELECT status, starts_at, ends_at FROM maintenances WHERE id = ?")
            .bind(&maintenance_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((current_status, starts_at, ends_at)) = existing else {
        return Err(SlabError::not_found("Maintenance window not found."));
    };

    let (next_starts_at, next_ends_at) = match next_status {
        "in_progress" if current_status == "scheduled" => {
            let planned_duration = match (
                OffsetDateTime::parse(&starts_at, &Rfc3339).ok(),
                OffsetDateTime::parse(&ends_at, &Rfc3339).ok(),
            ) {
                (Some(s), Some(e)) => (e - s).max(Duration::minutes(5)),
                _ => Duration::minutes(30),
            };
            (now.clone(), format_rfc3339(now_dt + planned_duration))
        }
        "completed" => (starts_at, now.clone()),
        _ => (starts_at, ends_at),
    };

    sqlx::query(
        "UPDATE maintenances SET status = ?, starts_at = ?, ends_at = ?, updated_at = ? WHERE id = ?",
    )
    .bind(next_status)
    .bind(&next_starts_at)
    .bind(&next_ends_at)
    .bind(&now)
    .bind(&maintenance_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    let msg = if next_status == "completed" {
        "Maintenance marked complete."
    } else {
        "Maintenance started."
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
    use slabs::prelude::*;
    use slabs::time::{format_description::well_known::Rfc3339, Duration, OffsetDateTime};

    #[tokio::test]
    async fn transitions_maintenance_from_scheduled_to_completed() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let mid = id::new("mnt");
        let t_start = app.ctx.clock.now();
        let now = format_rfc3339(t_start);
        let original_end = format_rfc3339(t_start + Duration::hours(2));
        sqlx::query(
            "INSERT INTO maintenances (id, title, body_md, starts_at, ends_at, status, created_by, created_at, updated_at) \
             VALUES (?, 'Upgrade', '', ?, ?, 'scheduled', 'usr_1', ?, ?)",
        )
        .bind(&mid)
        .bind(&now)
        .bind(&original_end)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.post_plain_form_with_cookie(
            &format!("/maintenance/{mid}/status"),
            &cookie,
            "status=completed",
        )
        .await
        .assert_redirect("/incidents");
        let t_completed = app.ctx.clock.now();

        let (status, ends_at): (String, String) =
            sqlx::query_as("SELECT status, ends_at FROM maintenances WHERE id = ?")
                .bind(&mid)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(status, "completed");
        let ends_dt = OffsetDateTime::parse(&ends_at, &Rfc3339).unwrap();
        assert!(ends_dt >= t_start && ends_dt <= t_completed);

        // Starting a future-scheduled window early shifts starts_at to now and preserves duration.
        let future_id = id::new("mnt");
        let t0 = app.ctx.clock.now();
        let future_start = format_rfc3339(t0 + Duration::hours(24));
        let future_end = format_rfc3339(t0 + Duration::hours(25));
        sqlx::query(
            "INSERT INTO maintenances (id, title, body_md, starts_at, ends_at, status, created_by, created_at, updated_at) \
             VALUES (?, 'Future', '', ?, ?, 'scheduled', 'usr_1', ?, ?)",
        )
        .bind(&future_id)
        .bind(&future_start)
        .bind(&future_end)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.post_plain_form_with_cookie(
            &format!("/maintenance/{future_id}/status"),
            &cookie,
            "status=in_progress",
        )
        .await
        .assert_redirect("/incidents");
        let t1 = app.ctx.clock.now();

        let (st2, s2, e2): (String, String, String) =
            sqlx::query_as("SELECT status, starts_at, ends_at FROM maintenances WHERE id = ?")
                .bind(&future_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(st2, "in_progress");
        let s2_dt = OffsetDateTime::parse(&s2, &Rfc3339).unwrap();
        let e2_dt = OffsetDateTime::parse(&e2, &Rfc3339).unwrap();
        assert!(s2_dt >= t0 && s2_dt <= t1);
        assert_eq!(e2_dt - s2_dt, Duration::hours(1));
    }
}
