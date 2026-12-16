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
    SlabDef::post("/subscribe/confirm", handle)
        .name("subscribers.confirm_post")
        .summary("Confirm a status alert subscription via a verified signed POST request")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct ConfirmQuery {
    pub id: String,
}

#[derive(Debug, Serialize)]
struct ConfirmOutput {
    id: String,
    confirmed: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    uri: Uri,
    headers: HeaderMap,
    jar: CookieJar,
    SlabQuery(q): SlabQuery<ConfirmQuery>,
) -> SlabResult<Response> {
    if !ctx.auth.verify_signed_uri(&uri) {
        return Err(SlabError::forbidden("invalid or expired confirmation link"));
    }

    let now = ctx.clock.now_rfc3339();
    let updated = sqlx::query(
        "UPDATE subscribers
         SET confirmed = 1, confirmed_at = COALESCE(confirmed_at, ?)
         WHERE id = ?",
    )
    .bind(&now)
    .bind(&q.id)
    .execute(ctx.db.writer())
    .await?;

    if updated.rows_affected() == 0 {
        return Err(SlabError::not_found("subscription not found"));
    }

    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(ConfirmOutput {
                id: q.id,
                confirmed: true,
            }),
        )
            .into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_status(),
        &Flash::success("Subscription confirmed. You will receive outage and recovery emails."),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;
    use std::time::Duration;

    #[tokio::test]
    async fn signed_post_confirms_subscription_and_returns_json_when_requested() {
        let app = crate::test_app().await;
        let sub_id = id::new("sub");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at)
             VALUES (?, 'postconfirm@example.com', 0, ?)",
        )
        .bind(&sub_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let signed = app
            .ctx
            .auth
            .sign_url(
                &format!("/subscribe/confirm?id={sub_id}"),
                Duration::from_secs(3600),
            )
            .unwrap();
        let req = axum::http::Request::builder()
            .method(axum::http::Method::POST)
            .uri(&signed)
            .header(axum::http::header::ACCEPT, "application/json")
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.request(req).await;
        res.assert_ok().assert_contains("\"confirmed\":true");
    }

    #[tokio::test]
    async fn browser_post_confirms_and_redirects_to_status_page() {
        let app = crate::test_app().await;
        let sub_id = id::new("sub");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at)
             VALUES (?, 'browserconfirm@example.com', 0, ?)",
        )
        .bind(&sub_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let signed = app
            .ctx
            .auth
            .sign_url(
                &format!("/subscribe/confirm?id={sub_id}"),
                Duration::from_secs(3600),
            )
            .unwrap();
        let cookie = app.acting_as("usr_member", "member").await;
        app.post_plain_form_with_cookie(&signed, &cookie, "")
            .await
            .assert_redirect("/");

        let (confirmed,): (i64,) = sqlx::query_as("SELECT confirmed FROM subscribers WHERE id = ?")
            .bind(&sub_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(confirmed, 1);
    }
}
