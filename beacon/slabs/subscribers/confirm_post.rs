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

    let session = ctx.auth.optional_session(&jar).await?;
    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;
    let confirmed: Option<(String,)> = sqlx::query_as(
        "UPDATE subscribers
         SET confirmed = 1, confirmed_at = COALESCE(confirmed_at, ?)
         WHERE id = ?
         RETURNING email",
    )
    .bind(&now)
    .bind(&q.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((email,)) = confirmed else {
        return Err(SlabError::not_found("subscription not found"));
    };

    // The link also verifies the account with this email, but only in a browser already signed in
    // to that account. Otherwise someone could sign up with another person's address and get the
    // account verified when the address owner confirms the subscription email.
    let account_verified = match session.as_ref() {
        Some(session) => {
            sqlx::query(
                "UPDATE users SET email_verified_at = ?
                 WHERE id = ? AND email = ? AND email_verified_at IS NULL",
            )
            .bind(&now)
            .bind(&session.user_id)
            .bind(&email)
            .execute(&mut *tx)
            .await?
            .rows_affected()
                > 0
        }
        None => false,
    };

    tx.commit().await?;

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

    let message = if account_verified {
        "Email verified and subscription confirmed. You will receive Beacon Probes status alerts."
    } else {
        "Subscription confirmed. You will receive Beacon Probes status alerts."
    };
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_status(),
        &Flash::success(message),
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
    async fn verifies_the_account_only_when_signed_in_as_the_subscriber() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        for (user_id, email) in [
            ("usr_owner", "owner@example.com"),
            ("usr_other", "other@example.com"),
        ] {
            sqlx::query(
                "INSERT INTO users (id, email, name, password_hash, role, created_at)
                 VALUES (?, ?, 'Person', 'hash', 'admin', ?)",
            )
            .bind(user_id)
            .bind(email)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }
        let confirm_url = |sub_id: &str| {
            app.ctx
                .auth
                .sign_url(
                    &format!("/subscribe/confirm?id={sub_id}"),
                    Duration::from_secs(3600),
                )
                .unwrap()
        };
        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at)
             VALUES ('sub_owner', 'owner@example.com', 0, ?)",
        )
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Signed in as someone else: the subscription is confirmed, no account is verified.
        let other_cookie = app.acting_as("usr_other", "admin").await;
        app.post_plain_form_with_cookie(&confirm_url("sub_owner"), &other_cookie, "")
            .await
            .assert_redirect("/dashboard");
        assert!(!is_verified(&app, "usr_owner").await);
        assert!(!is_verified(&app, "usr_other").await);

        // The same link opened while signed in as the subscriber's account verifies it.
        let owner_cookie = app.acting_as("usr_owner", "admin").await;
        app.post_plain_form_with_cookie(&confirm_url("sub_owner"), &owner_cookie, "")
            .await
            .assert_redirect("/dashboard");
        assert!(is_verified(&app, "usr_owner").await);
    }

    async fn is_verified(app: &slabs::test::TestApp, user_id: &str) -> bool {
        let (at,): (Option<String>,) =
            sqlx::query_as("SELECT email_verified_at FROM users WHERE id = ?")
                .bind(user_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        at.is_some()
    }
}
