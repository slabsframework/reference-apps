use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{issue_reset_code, remember_email, render_forgot_page};

pub fn slab() -> SlabDef {
    SlabDef::post("/password/forgot", handle)
        .name("password_resets.request_code")
        .summary(
            "Email a one-time password reset code without revealing whether the account exists",
        )
        .public()
}

#[derive(Debug, Deserialize)]
struct RequestCodeInput {
    #[serde(default)]
    email: String,
    /// `"1"` when the request comes from the code page's "Send a new code" button.
    #[serde(default)]
    resend: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<RequestCodeInput>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_lowercase();

    let mut v = Validate::new();
    v.email("email", &email);
    if !v.is_empty() {
        let page = render_forgot_page(&ctx, &jar, None, input.email.trim(), v.errors()).await?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    }

    ctx.rate_limit.check_in("password_reset_ip", &ip, 10, 300)?;
    ctx.rate_limit
        .check_in("password_reset_email", &email, 3, 900)?;

    let user: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(ctx.db.reader())
        .await?;

    if user.is_some() {
        let code = issue_reset_code(&ctx, &email).await?;
        let mut tx = ctx.db.begin().await?;
        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "send_alert_email",
                json!({
                    "is_auth_email": true,
                    "to": email,
                    "subject": format!("{code} is your Beacon Probes password reset code"),
                    "headline": "Reset your Beacon Probes password",
                    "code": code,
                    "body": "Enter this code on Beacon Probes to choose a new password. The code expires in 15 minutes.\nIf you did not ask to reset your password, you can ignore this email. Your password has not changed.",
                }),
            )
            .await?;
        tx.commit().await?;
    }

    // Unknown addresses get the same response, so this form cannot reveal who has an account.
    let jar = remember_email(&ctx, jar, &email)?;
    let code_page = crate::routes::password_resets::show_code();
    if input.resend == "1" {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            code_page,
            &Flash::info(
                "If an account exists for that email address, we sent a new code. Use the newest one.",
            ),
        ));
    }
    Ok((jar, Redirect::to(code_page)).into_response())
}

#[cfg(test)]
mod tests {
    async fn reset_emails(app: &slabs::test::TestApp) -> Vec<serde_json::Value> {
        app.enqueued_jobs()
            .await
            .into_iter()
            .filter(|job| job.job_name == "send_alert_email")
            .map(|job| serde_json::from_str::<serde_json::Value>(&job.payload_json).unwrap())
            .filter(|payload| {
                payload["subject"]
                    .as_str()
                    .is_some_and(|s| s.ends_with(" is your Beacon Probes password reset code"))
            })
            .collect()
    }

    #[tokio::test]
    async fn emails_a_code_only_to_existing_accounts_without_revealing_which() {
        let app = crate::test_app().await;

        let unknown = app
            .post_plain_form("/password/forgot", "email=nobody@example.test")
            .await;
        unknown.assert_redirect("/password/code");
        assert!(unknown.cookie("beacon_password_reset_email").is_some());

        let known = app
            .post_plain_form("/password/forgot", "email=USR_MEMBER@example.test")
            .await;
        known.assert_redirect("/password/code");
        assert!(known.cookie("beacon_password_reset_email").is_some());

        let emails = reset_emails(&app).await;
        assert_eq!(emails.len(), 1, "only the existing account gets an email");
        let payload = &emails[0];
        assert_eq!(payload["to"], "usr_member@example.test");
        let code = payload["code"].as_str().unwrap();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(
            payload["subject"],
            format!("{code} is your Beacon Probes password reset code")
        );
        assert!(payload["body"]
            .as_str()
            .unwrap()
            .contains("Your password has not changed."));
    }

    #[tokio::test]
    async fn rejects_an_invalid_email_address() {
        let app = crate::test_app().await;
        let res = app
            .post_plain_form("/password/forgot", "email=not-an-email")
            .await;
        res.assert_unprocessable()
            .assert_contains("value=\"not-an-email\"")
            .assert_contains("<!DOCTYPE html>");
        assert!(res.cookie("beacon_password_reset_email").is_none());
        assert!(reset_emails(&app).await.is_empty());
    }

    #[tokio::test]
    async fn resending_flashes_a_notice() {
        let app = crate::test_app().await;
        let mut client = app.client();
        client
            .post_plain_form("/password/forgot", "email=usr_member@example.test&resend=1")
            .await
            .assert_redirect("/password/code");
        client
            .get("/password/code")
            .await
            .assert_ok()
            .assert_contains("we sent a new code");
    }

    #[tokio::test]
    async fn rate_limits_requests_per_email_address() {
        let app = crate::test_app().await;
        for _ in 0..3 {
            app.post_plain_form("/password/forgot", "email=usr_member@example.test")
                .await
                .assert_redirect("/password/code");
        }
        app.post_plain_form("/password/forgot", "email=usr_member@example.test")
            .await
            .assert_status(axum::http::StatusCode::TOO_MANY_REQUESTS);
    }
}
