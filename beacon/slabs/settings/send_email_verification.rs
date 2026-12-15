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
    error_flash_message, prefers_html_page, EMAIL_VERIFICATION_PURPOSE,
};

const CODE_TTL_MINUTES: i64 = 15;
/// Gmail's copy-code extractor skips an all-letter token, so reissue until the
/// code contains a digit. Each issue replaces the previous code for this email.
const CODE_GENERATION_ATTEMPTS: usize = 16;

pub fn slab() -> SlabDef {
    SlabDef::post("/account/email-verification/send", handle)
        .name("settings.send_email_verification")
        .summary("Send a 6-character email verification code to the signed-in user")
}

#[derive(Debug, Deserialize)]
struct SendVerificationInput {
    #[serde(default)]
    next: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<SendVerificationInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let return_to = safe_return_path(&input.next, crate::routes::settings::show_settings());

    if let Err(err) = ctx
        .rate_limit
        .check_in("verify_email_ip", &ip, 10, 300)
        .and_then(|_| {
            ctx.rate_limit
                .check_in("verify_email_user", &session.user_id, 3, 900)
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

    let user: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT email, email_verified_at FROM users WHERE id = ?")
            .bind(&session.user_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    let Some((email, verified_at)) = user else {
        return Err(SlabError::not_found("Account not found."));
    };

    if verified_at.is_some() {
        let message = "Your email address is already verified.";
        if wants_json(&headers) {
            return Ok((
                StatusCode::OK,
                Json(json!({ "status": "already_verified", "message": message })),
            )
                .into_response());
        }
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            return_to,
            &Flash::info(message),
        ));
    }

    let mut issued = ctx
        .auth
        .issue_magic_link(&email, EMAIL_VERIFICATION_PURPOSE, CODE_TTL_MINUTES)
        .await?;
    for _ in 1..CODE_GENERATION_ATTEMPTS {
        if issued.code.bytes().any(|b| b.is_ascii_digit()) {
            break;
        }
        issued = ctx
            .auth
            .issue_magic_link(&email, EMAIL_VERIFICATION_PURPOSE, CODE_TTL_MINUTES)
            .await?;
    }

    let mut tx = ctx.db.begin().await?;
    let _job_id = ctx
        .jobs
        .enqueue_in_tx(
            &mut tx,
            "send_alert_email",
            json!({
                "is_auth_email": true,
                "to": email,
                "subject": "Verify your Beacon Probes email address",
                "headline": "Verify your email address",
                "code": issued.code,
                "body": "Enter this code in Beacon Probes to verify your email address. This code expires in 15 minutes. If you did not ask for it, you can ignore this email.",
            }),
        )
        .await?;
    tx.commit().await?;

    let message = format!("Verification code sent to {email}.");
    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(json!({ "status": "sent", "message": message })),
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
    use axum::http::StatusCode;

    #[tokio::test]
    async fn unverified_user_receives_code_and_verified_user_enqueues_nothing() {
        let app = crate::test_app().await;
        app.post_form("/account/email-verification/send", "")
            .await
            .assert_unauthorized();

        let signup = app
            .post_form(
                "/signup",
                "name=Nora&email=nora@example.com&password=strong-password-1",
            )
            .await;
        let cookie = signup.session_cookie().expect("session cookie");

        let sent = app
            .post_plain_form_with_cookie(
                "/account/email-verification/send",
                &cookie,
                "next=/organization",
            )
            .await;
        sent.assert_redirect("/organization");

        let jobs = app.enqueued_jobs().await;
        let verify_job = jobs
            .iter()
            .find(|job| {
                job.job_name == "send_alert_email"
                    && job
                        .payload_json
                        .contains("Verify your Beacon Probes email address")
            })
            .expect("verification email job");
        let payload: serde_json::Value = serde_json::from_str(&verify_job.payload_json).unwrap();
        assert_eq!(payload["to"], "nora@example.com");
        assert_eq!(payload["is_auth_email"], true);
        let code = payload["code"].as_str().expect("code");
        assert_eq!(code.len(), 6);
        assert!(code.bytes().any(|b| b.is_ascii_digit()));

        // Unsafe return paths fall back to /account.
        app.post_plain_form_with_cookie(
            "/account/email-verification/send",
            &cookie,
            "next=https://evil.example",
        )
        .await
        .assert_redirect("/account");

        // Fourth request within 15 minutes hits the per-user rate limit.
        app.post_plain_form_with_cookie("/account/email-verification/send", &cookie, "")
            .await
            .assert_redirect("/account");
        app.post_plain_form_with_cookie("/account/email-verification/send", &cookie, "")
            .await
            .assert_status(StatusCode::TOO_MANY_REQUESTS);

        // Already-verified user does not enqueue another email.
        let before = app.enqueued_jobs().await.len();
        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        app.post_plain_form_with_cookie(
            "/account/email-verification/send",
            &admin_cookie,
            "next=/organization",
        )
        .await
        .assert_redirect("/organization");
        assert_eq!(app.enqueued_jobs().await.len(), before);
    }
}
