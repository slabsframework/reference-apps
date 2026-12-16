use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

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

    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: single-tenant flat team where all teammates manage maintenance windows
    let updated = sqlx::query("UPDATE maintenances SET status = ?, updated_at = ? WHERE id = ?")
        .bind(next_status)
        .bind(&now)
        .bind(&maintenance_id)
        .execute(&mut *tx)
        .await?;
    if updated.rows_affected() == 0 {
        return Err(SlabError::not_found("Maintenance window not found."));
    }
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
    use slabs::prelude::id;

    #[tokio::test]
    async fn transitions_maintenance_from_scheduled_to_completed() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let mid = id::new("mnt");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO maintenances (id, title, body_md, starts_at, ends_at, status, created_by, created_at, updated_at) \
             VALUES (?, 'Upgrade', '', ?, ?, 'scheduled', 'usr_1', ?, ?)",
        )
        .bind(&mid)
        .bind(&now)
        .bind(&now)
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

        let (status,): (String,) = sqlx::query_as("SELECT status FROM maintenances WHERE id = ?")
            .bind(&mid)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(status, "completed");
    }
}
