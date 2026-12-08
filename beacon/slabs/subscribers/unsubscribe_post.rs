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
    SlabDef::post("/subscribe/unsubscribe", handle)
        .name("subscribers.unsubscribe_post")
        .summary("Unsubscribe an email address from status alerts via a signed POST request")
        .public()
        .skip_csrf()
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
    if !ctx.auth.verify_signed_uri(&uri) {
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
        &headers,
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
    async fn signed_post_unsubscribes_and_supports_one_click_clients() {
        let app = crate::test_app().await;
        let sub_id = id::new("sub");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at, confirmed_at)
             VALUES (?, 'oneclick@example.com', 1, ?, ?)",
        )
        .bind(&sub_id)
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
        let req = axum::http::Request::builder()
            .method(axum::http::Method::POST)
            .uri(&signed)
            .header(axum::http::header::ACCEPT, "application/json")
            .body(axum::body::Body::from("List-Unsubscribe=One-Click"))
            .unwrap();
        app.request(req)
            .await
            .assert_ok()
            .assert_contains("\"unsubscribed\":true");
    }
}
