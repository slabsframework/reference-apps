use axum::extract::{Path, State};
use axum::Json;
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{
    load_current_organization, STATUS_SUMMARY_CACHE_KEY,
};

pub fn slab() -> SlabDef {
    SlabDef::patch("/monitors/{monitor_id}/position", handle)
        .name("monitors.reorder")
        .summary("Reorder a monitor between two neighbors using fractional positioning")
}

#[derive(Debug, Deserialize)]
struct ReorderInput {
    before_id: Option<String>,
    after_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ReorderResponse {
    id: String,
    position: f64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(monitor_id): Path<String>,
    SlabJson(input): SlabJson<ReorderInput>,
) -> SlabResult<Json<ReorderResponse>> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    ctx.rate_limit
        .check_in("monitor_reorder", &org.id, 60, 300)?;

    // slabs:allow-unscoped: current organization membership resolved before the query
    let exists: Option<(String,)> =
        sqlx::query_as("SELECT id FROM monitors WHERE id = ? AND organization_id = ?")
            .bind(&monitor_id)
            .bind(&org.id)
            .fetch_optional(ctx.db.reader())
            .await?;
    if exists.is_none() {
        return Err(SlabError::not_found("monitor not found"));
    }

    let before_pos = match input.before_id.as_deref().filter(|s| !s.is_empty()) {
        Some(bid) => {
            let row: Option<(f64,)> = sqlx::query_as(
                "SELECT position FROM monitors WHERE id = ? AND organization_id = ?",
            )
            .bind(bid)
            .bind(&org.id)
            .fetch_optional(ctx.db.reader())
            .await?;
            Some(
                row.ok_or_else(|| SlabError::not_found("before_id monitor not found"))?
                    .0,
            )
        }
        None => None,
    };

    let after_pos = match input.after_id.as_deref().filter(|s| !s.is_empty()) {
        Some(aid) => {
            let row: Option<(f64,)> = sqlx::query_as(
                "SELECT position FROM monitors WHERE id = ? AND organization_id = ?",
            )
            .bind(aid)
            .bind(&org.id)
            .fetch_optional(ctx.db.reader())
            .await?;
            Some(
                row.ok_or_else(|| SlabError::not_found("after_id monitor not found"))?
                    .0,
            )
        }
        None => None,
    };

    let new_pos = position::between(before_pos, after_pos);
    let now = ctx.clock.now_rfc3339();

    sqlx::query(
        "UPDATE monitors SET position = ?, updated_at = ? WHERE id = ? AND organization_id = ?",
    )
    .bind(new_pos)
    .bind(&now)
    .bind(&monitor_id)
    .bind(&org.id)
    .execute(ctx.db.writer())
    .await?;

    if let Err(err) = ctx
        .scoped(&org.id)
        .cache
        .delete(STATUS_SUMMARY_CACHE_KEY)
        .await
    {
        tracing::warn!(
            error = %err,
            monitor_id = %monitor_id,
            "failed to invalidate status summary cache"
        );
    }

    Ok(Json(ReorderResponse {
        id: monitor_id,
        position: new_pos,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_monitor(app: &slabs::test::TestApp, slug: &str, pos: f64) -> String {
        let id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, ?, ?, 'https://example.com', 'GET', 200, 60, ?, 'up', 0, 1, 'usr_1', ?, ?)",
        )
        .bind(&id)
        .bind(slug)
        .bind(slug)
        .bind(pos)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        id
    }

    #[tokio::test]
    async fn reorders_monitor_between_two_neighbors_to_midpoint() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        let m1 = seed_monitor(&app, "first", 1.0).await;
        let m2 = seed_monitor(&app, "second", 2.0).await;
        let m3 = seed_monitor(&app, "third", 3.0).await;

        let resp = app
            .patch_json_with_cookie(
                &format!("/monitors/{m3}/position"),
                &cookie,
                &serde_json::json!({ "before_id": m1, "after_id": m2 }),
            )
            .await;
        resp.assert_ok();
        let body: ReorderResponse = resp.json();
        assert_eq!(body.id, m3);
        assert!((body.position - 1.5).abs() < f64::EPSILON);

        let (stored,): (f64,) = sqlx::query_as("SELECT position FROM monitors WHERE id = ?")
            .bind(&m3)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert!((stored - 1.5).abs() < f64::EPSILON);

        // Move m2 to the very top (before m1)
        let top_resp = app
            .patch_json_with_cookie(
                &format!("/monitors/{m2}/position"),
                &cookie,
                &serde_json::json!({ "before_id": null, "after_id": m1 }),
            )
            .await;
        top_resp.assert_ok();
        let top_body: ReorderResponse = top_resp.json();
        assert!(top_body.position < 1.0);

        // Move m1 to the very bottom (after m3)
        let bottom_resp = app
            .patch_json_with_cookie(
                &format!("/monitors/{m1}/position"),
                &cookie,
                &serde_json::json!({ "before_id": m3, "after_id": null }),
            )
            .await;
        bottom_resp.assert_ok();
        let bottom_body: ReorderResponse = bottom_resp.json();
        assert!(bottom_body.position > 1.5);
    }

    #[tokio::test]
    async fn missing_monitor_returns_404() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        app.patch_json_with_cookie(
            "/monitors/mon_missing/position",
            &cookie,
            &serde_json::json!({ "before_id": null, "after_id": null }),
        )
        .await
        .assert_not_found();
    }
}
