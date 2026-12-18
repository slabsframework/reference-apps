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
use std::time::Duration;

use super::_helpers::{rate_limited, LOGIN_EMAIL_COOKIE};
use crate::discovered_slabs::_layout::load_brand;

const LOGIN_PURPOSE: &str = "login";
const CODE_TTL_MINUTES: i64 = 15;

pub fn slab() -> SlabDef {
    SlabDef::post("/auth/code", handle)
        .name("auth.request_code")
        .summary("Email a 6-digit sign-in code to a team member or pending invitee")
        .public()
}

#[derive(Debug, Deserialize)]
struct RequestCodeInput {
    #[serde(default)]
    email: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<RequestCodeInput>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_ascii_lowercase();

    let mut v = Validate::new();
    v.email("email", &email);
    if let Err(err) = v.finish() {
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::auth::show_login(),
                &Flash::error("Enter a valid email address."),
            ));
        }
        return Err(err);
    }

    if let Err(err) = ctx
        .rate_limit
        .check_in("login_code_ip", &ip, 10, 300)
        .and_then(|_| ctx.rate_limit.check_in("login_code_email", &email, 3, 900))
    {
        return rate_limited(&ctx, &headers, jar, err, "code requests");
    }

    let existing_user: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(ctx.db.reader())
        .await?;

    let pending_invite: Option<(String,)> = if existing_user.is_none() {
        sqlx::query_as("SELECT id FROM team_invitations WHERE email = ? AND accepted_at IS NULL")
            .bind(&email)
            .fetch_optional(ctx.db.reader())
            .await?
    } else {
        None
    };

    if existing_user.is_some() || pending_invite.is_some() {
        let brand = load_brand(&ctx).await;
        let issued = ctx
            .auth
            .issue_magic_link(&email, LOGIN_PURPOSE, CODE_TTL_MINUTES)
            .await?;

        let mut tx = ctx.db.begin().await?;
        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "send_alert_email",
                json!({
                    "is_auth_email": true,
                    "to": email,
                    "subject": format!("{} is your {} verification code", issued.code, brand.site_name),
                    "headline": format!("Sign in to {}", brand.site_name),
                    "code": issued.code,
                    "body": "This code expires in 15 minutes. If you did not ask for it, you can ignore this email.",
                }),
            )
            .await?;
        tx.commit().await?;
    }

    let jar = jar.add(ctx.auth.sign_cookie(
        LOGIN_EMAIL_COOKIE,
        &email,
        Duration::from_secs(15 * 60),
    )?);

    let message = "If that email is on this team, we sent a 6-digit sign-in code.";
    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            jar,
            Json(json!({ "status": "sent", "message": message })),
        )
            .into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::auth::show_login(),
        &Flash::info(message),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn sends_six_digit_code_only_to_team_members_without_enumerating() {
        let app = crate::test_app().await;

        app.post_plain_form("/auth/code", "email=stranger@example.test")
            .await
            .assert_redirect("/login");
        assert!(app.enqueued_jobs().await.is_empty());

        let res = app
            .post_plain_form("/auth/code", "email=usr_1@example.test")
            .await;
        res.assert_redirect("/login");
        assert!(res.cookie("beacon_login_email").is_some());

        let jobs = app.enqueued_jobs().await;
        assert_eq!(jobs.len(), 1);
        let payload: serde_json::Value = serde_json::from_str(&jobs[0].payload_json).unwrap();
        let code = payload["code"].as_str().unwrap();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|b| b.is_ascii_digit()));
        assert!(payload["subject"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{code} is your ")));
    }

    #[tokio::test]
    async fn flashes_rate_limit_to_browsers_and_keeps_429_for_api_clients() {
        use axum::{
            body::Body,
            http::{header, Method, Request, StatusCode},
        };

        let app = crate::test_app().await;
        let post = |accept: &'static str| {
            Request::builder()
                .method(Method::POST)
                .uri("/auth/code")
                .header(header::ACCEPT, accept)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("email=usr_1@example.test"))
                .unwrap()
        };

        for _ in 0..3 {
            app.request(post("text/html"))
                .await
                .assert_redirect("/login");
        }

        let limited = app.request(post("text/html")).await;
        limited.assert_redirect("/login");
        app.get_with_cookie("/login", &limited.cookies())
            .await
            .assert_ok()
            .assert_contains("Too many code requests. Wait a few minutes, then try again.");

        app.request(post("application/json"))
            .await
            .assert_status(StatusCode::TOO_MANY_REQUESTS);
    }
}
