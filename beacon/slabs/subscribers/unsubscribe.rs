use axum::{
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/subscribe/unsubscribe", handle)
        .name("subscribers.unsubscribe")
        .summary("Unsubscribe an email address from status alerts using a signed URL")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct UnsubQuery {
    pub id: String,
}

#[derive(Debug, Serialize)]
struct UnsubOutput {
    id: String,
    unsubscribed: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    uri: Uri,
    headers: HeaderMap,
    jar: CookieJar,
    SlabQuery(q): SlabQuery<UnsubQuery>,
) -> SlabResult<Response> {
    let signed_target = uri
        .path_and_query()
        .map(axum::http::uri::PathAndQuery::as_str)
        .unwrap_or_else(|| uri.path());
    if !ctx.auth.verify_signed_url(signed_target) {
        return Err(SlabError::forbidden("invalid or expired unsubscribe link"));
    }

    sqlx::query("DELETE FROM subscribers WHERE id = ?")
        .bind(&q.id)
        .execute(ctx.db.writer())
        .await?;

    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(UnsubOutput {
                id: q.id,
                unsubscribed: true,
            }),
        )
            .into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        crate::routes::status::show_status(),
        &Flash::info("You have been unsubscribed from Beacon Probes status alerts."),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;
    use std::time::Duration;

    #[tokio::test]
    async fn valid_signed_url_removes_subscriber_and_tampered_url_returns_403() {
        let app = crate::test_app().await;
        let sub_id = id::new("sub");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at, confirmed_at)
             VALUES (?, ?, 1, ?, ?)",
        )
        .bind(&sub_id)
        .bind("unsub@example.com")
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let signed = app
            .ctx
            .auth
            .sign_url(
                &format!("/subscribe/unsubscribe?id={sub_id}"),
                Duration::from_secs(3600),
            )
            .unwrap();

        // Tampered signature returns 403 and preserves subscriber
        let tampered = format!("{signed}x");
        app.get(&tampered).await.assert_forbidden();

        let still_there: Option<(String,)> =
            sqlx::query_as("SELECT id FROM subscribers WHERE id = ?")
                .bind(&sub_id)
                .fetch_optional(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(still_there.is_some());

        // Valid signed URL deletes subscriber
        app.get(&signed).await.assert_redirect("/dashboard");

        let removed: Option<(String,)> = sqlx::query_as("SELECT id FROM subscribers WHERE id = ?")
            .bind(&sub_id)
            .fetch_optional(app.ctx.db.reader())
            .await
            .unwrap();
        assert!(removed.is_none());
    }
}
