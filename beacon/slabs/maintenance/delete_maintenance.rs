use axum::{
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::delete("/maintenance/{maintenance_id}", handle)
        .name("maintenance.delete")
        .summary("Cancel and remove a maintenance window")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    uri: Uri,
    Path(maintenance_id): Path<String>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    html::verify_action_token_header(
        &ctx.auth,
        &session.id,
        &Method::DELETE,
        uri.path(),
        &headers,
    )?;

    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: single-tenant flat team where all teammates manage maintenance windows
    let res = sqlx::query("DELETE FROM maintenances WHERE id = ?")
        .bind(&maintenance_id)
        .execute(&mut *tx)
        .await?;
    if res.rows_affected() == 0 {
        return Err(SlabError::not_found("Maintenance window not found."));
    }
    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    if htmx::is_htmx(&headers) {
        return Ok((
            StatusCode::OK,
            htmx::oob_delete(&format!("maintenance-row-{maintenance_id}")),
        )
            .into_response());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Method, Request},
    };
    use slabs::prelude::{html, id};

    #[tokio::test]
    async fn cancels_maintenance_with_action_token() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let (session_id,): (String,) =
            sqlx::query_as("SELECT id FROM slabs_sessions WHERE user_id = 'usr_1' LIMIT 1")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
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

        let path = format!("/maintenance/{mid}");
        let token = html::action_token(&app.ctx.auth, &session_id, &Method::DELETE, &path);
        let req = Request::builder()
            .method(Method::DELETE)
            .uri(&path)
            .header("cookie", &cookie)
            .header(html::ACTION_TOKEN_HEADER, token)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        app.request(req).await.assert_ok();
    }
}
