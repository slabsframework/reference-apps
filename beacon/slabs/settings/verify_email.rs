use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{
    error_flash_message, mark_email_verified_in_tx, prefers_html_page, EMAIL_VERIFICATION_PURPOSE,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/account/email-verification/verify", handle)
        .name("settings.verify_email")
        .summary("Verify the signed-in user's email address with a 6-character code")
}

#[derive(Debug, Deserialize)]
struct VerifyEmailInput {
    #[serde(default)]
    code: String,
    #[serde(default)]
    next: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<VerifyEmailInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let return_to = safe_return_path(&input.next, crate::routes::settings::show_settings());

    let code = input.code.trim();
    let mut v = Validate::new();
    v.required("code", code);
    if let Err(err) = v.finish() {
        if prefers_html_page(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                return_to,
                &Flash::error("Enter the verification code sent to your email address."),
            ));
        }
        return Err(err);
    }

    if let Err(err) = ctx
        .rate_limit
        .check_in("verify_email_check_ip", &ip, 15, 300)
        .and_then(|_| {
            ctx.rate_limit
                .check_in("verify_email_check_user", &session.user_id, 10, 300)
        })
    {
        if prefers_html_page(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                return_to,
                &Flash::error(error_flash_message(&err)),
            ));
        }
        return Err(err);
    }

    let user: Option<(String,)> = sqlx::query_as("SELECT email FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await?;
    let Some((email,)) = user else {
        return Err(SlabError::not_found("Account not found."));
    };

    let consumed = ctx
        .auth
        .consume_magic_link(&email, EMAIL_VERIFICATION_PURPOSE, code)
        .await?;

    if consumed.is_none() {
        let message = "Invalid or expired verification code.";
        if wants_json(&headers) {
            return Err(SlabError::validation("code", message));
        }
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            return_to,
            &Flash::error(message),
        ));
    }

    let mut tx = ctx.db.begin().await?;
    let first_verification = mark_email_verified_in_tx(&ctx, &mut tx, &session.user_id).await?;
    if first_verification {
        ctx.audit
            .record_in_tx(
                &mut tx,
                Some(&session.user_id),
                "user.email_verified",
                "user",
                &session.user_id,
                &json!({ "email": email }),
            )
            .await?;
    }
    tx.commit().await?;

    let message = "Email address verified.";
    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(json!({ "status": "verified", "message": message })),
        )
            .into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        return_to,
        &Flash::success(message),
    ))
}

#[cfg(test)]
mod tests {
    use crate::discovered_slabs::_organizations::EMAIL_VERIFICATION_PURPOSE;

    #[tokio::test]
    async fn verifies_signed_in_user_email_and_unlocks_invitations() {
        let app = crate::test_app().await;
        app.post_form("/account/email-verification/verify", "code=ABC234")
            .await
            .assert_unauthorized();

        let signup = app
            .post_form(
                "/signup",
                "name=Sam&email=sam@example.com&password=strong-password-1",
            )
            .await;
        let cookie = signup.session_cookie().expect("session cookie");

        // Wrong code does not verify the account.
        app.post_plain_form_with_cookie(
            "/account/email-verification/verify",
            &cookie,
            "code=WRONG1&next=/organization",
        )
        .await
        .assert_redirect("/organization");

        let (verified_before,): (Option<String>,) =
            sqlx::query_as("SELECT email_verified_at FROM users WHERE email = 'sam@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(verified_before.is_none());

        // A login magic-link code cannot be used on the verify_email endpoint.
        let login_code = app
            .ctx
            .auth
            .issue_magic_link("sam@example.com", "login", 15)
            .await
            .unwrap();
        app.post_plain_form_with_cookie(
            "/account/email-verification/verify",
            &cookie,
            &format!("code={}&next=/organization", login_code.code),
        )
        .await
        .assert_redirect("/organization");
        let (still_unverified,): (Option<String>,) =
            sqlx::query_as("SELECT email_verified_at FROM users WHERE email = 'sam@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(still_unverified.is_none());

        // Valid verify_email code verifies the account and unlocks admin invitations.
        let issued = app
            .ctx
            .auth
            .issue_magic_link("sam@example.com", EMAIL_VERIFICATION_PURPOSE, 15)
            .await
            .unwrap();
        app.post_plain_form_with_cookie(
            "/account/email-verification/verify",
            &cookie,
            &format!("code={}&next=/organization", issued.code),
        )
        .await
        .assert_redirect("/organization");

        let (verified_after,): (Option<String>,) =
            sqlx::query_as("SELECT email_verified_at FROM users WHERE email = 'sam@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(verified_after.is_some());

        app.post_form_with_cookie(
            "/organization/invitations",
            &cookie,
            "email_1=second-admin@example.com&role_1=admin",
        )
        .await
        .assert_redirect("/organization");

        let (role,): (String,) = sqlx::query_as(
            "SELECT role FROM organization_invitations WHERE email = 'second-admin@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(role, "admin");
    }
}
