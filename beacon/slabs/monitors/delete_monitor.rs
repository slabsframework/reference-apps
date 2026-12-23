use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::delete("/monitors/{monitor_id}", handle)
        .name("monitors.delete")
        .summary("Delete a monitor and its check history")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    uri: Uri,
    Path(monitor_id): Path<String>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    if let Err(err) = html::verify_action_token_header(
        &ctx.auth,
        &session.id,
        &Method::DELETE,
        uri.path(),
        &headers,
    ) {
        if htmx::is_htmx(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::monitors::list_monitors(),
                &Flash::warning("This page expired, so nothing was deleted. Try again."),
            ));
        }
        return Err(err);
    }
    ctx.rate_limit
        .check_in("monitor_delete", &session.user_id, 20, 300)?;

    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: single-tenant flat team where all teammates manage monitors
    let deleted: Option<(String,)> =
        sqlx::query_as("DELETE FROM monitors WHERE id = ? RETURNING name")
            .bind(&monitor_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((name,)) = deleted else {
        return Err(SlabError::not_found("Monitor not found."));
    };

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "monitor.deleted",
            "monitor",
            &monitor_id,
            &serde_json::json!({}),
        )
        .await?;
    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    // The Delete button lives on the monitor's own page, which no longer exists after this.
    if htmx::is_htmx(&headers) {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            crate::routes::monitors::list_monitors(),
            &Flash::success(format!("Deleted {name} and its check history.")),
        ));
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
    async fn deletes_monitor_with_valid_action_token() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let (session_id,): (String,) =
            sqlx::query_as("SELECT id FROM slabs_sessions WHERE user_id = 'usr_1' LIMIT 1")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();

        let mon_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'API', 'api', 'https://api.example.com', 'GET', 0, 60, 10.0, 'up', 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let path = format!("/monitors/{mon_id}");
        let token = html::action_token(&app.ctx.auth, &session_id, &Method::DELETE, &path);
        let req = Request::builder()
            .method(Method::DELETE)
            .uri(&path)
            .header("cookie", &cookie)
            .header(html::ACTION_TOKEN_HEADER, token)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        // Deleting from the monitor page sends the teammate back to the list.
        app.request(req)
            .await
            .assert_header("hx-redirect", "/monitors");
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE id = ?")
            .bind(&mon_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
}
