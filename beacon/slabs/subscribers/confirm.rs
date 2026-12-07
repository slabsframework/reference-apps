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
    SlabDef::get("/subscribe/confirm", handle)
        .name("subscribers.confirm")
        .summary("Confirm a status alert subscription using a signed URL")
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
    let signed_target = uri
        .path_and_query()
        .map(axum::http::uri::PathAndQuery::as_str)
        .unwrap_or_else(|| uri.path());
    if !ctx.auth.verify_signed_url(signed_target) {
        return Err(SlabError::forbidden("invalid or expired confirmation link"));
    }

    let now = ctx.clock.now_rfc3339();
    let res = sqlx::query(
        "UPDATE subscribers
         SET confirmed = 1, confirmed_at = COALESCE(confirmed_at, ?)
         WHERE id = ?",
    )
    .bind(&now)
    .bind(&q.id)
    .execute(ctx.db.writer())
    .await?;

    if res.rows_affected() == 0 {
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
        jar,
        crate::routes::status::show_status(),
        &Flash::success("Subscription confirmed. You will receive Beacon Probes status alerts."),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;
    use std::time::Duration;

    #[tokio::test]
    async fn valid_signed_url_confirms_subscriber_and_tampered_url_returns_403() {
        let app = crate::test_app().await;
        let sub_id = id::new("sub");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at)
             VALUES (?, ?, 0, ?)",
        )
        .bind(&sub_id)
        .bind("confirm@example.com")
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Unsigned URL is forbidden
        app.get(&format!("/subscribe/confirm?id={sub_id}"))
            .await
            .assert_forbidden();

        // Tampered signature is forbidden
        let signed = app
            .ctx
            .auth
            .sign_url(
                &format!("/subscribe/confirm?id={sub_id}"),
                Duration::from_secs(3600),
            )
            .unwrap();
        let tampered = format!("{signed}0");
        app.get(&tampered).await.assert_forbidden();

        // Valid signed URL confirms subscription
        app.get(&signed).await.assert_redirect("/dashboard");

        let (confirmed, confirmed_at): (i64, Option<String>) =
            sqlx::query_as("SELECT confirmed, confirmed_at FROM subscribers WHERE id = ?")
                .bind(&sub_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(confirmed, 1);
        assert!(confirmed_at.is_some());
    }
}
