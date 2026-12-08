use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::{grant_reset, remembered_email, render_code_page, start_over, RESET_PURPOSE};

pub fn slab() -> SlabDef {
    SlabDef::post("/password/code", handle)
        .name("password_resets.verify_code")
        .summary("Check a password reset code and let this browser choose a new password")
        .public()
}

#[derive(Debug, Deserialize)]
struct VerifyCodeInput {
    #[serde(default)]
    code: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<VerifyCodeInput>,
) -> SlabResult<Response> {
    let Some(email) = remembered_email(&ctx, &jar) else {
        return Ok(start_over(&ctx, &headers, jar));
    };
    ctx.rate_limit
        .check_in("password_reset_verify_ip", &ip, 15, 300)?;
    ctx.rate_limit
        .check_in("password_reset_verify_email", &email, 10, 300)?;

    let code = input.code.trim();
    let account = if code.is_empty() {
        None
    } else if let Some(consumed) = ctx
        .auth
        .consume_magic_link(&email, RESET_PURPOSE, code)
        .await?
    {
        sqlx::query_as::<_, (String, String)>("SELECT id, password_hash FROM users WHERE email = ?")
            .bind(&consumed.email)
            .fetch_optional(ctx.db.reader())
            .await?
    } else {
        None
    };

    let Some((user_id, password_hash)) = account else {
        let mut v = Validate::new();
        v.push(
            "code",
            if code.is_empty() {
                "Enter the code from the email."
            } else {
                "That code is incorrect or has expired. Check your newest email or send a new code."
            },
        );
        let page = render_code_page(&ctx, &jar, None, &email, v.errors()).await?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    };

    let jar = grant_reset(&ctx, jar, &user_id, &password_hash)?;
    Ok((
        jar,
        Redirect::to(crate::routes::password_resets::show_new_password()),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    async fn client_with_email<'a>(
        app: &'a slabs::test::TestApp,
        email: &str,
    ) -> slabs::test::TestClient<'a> {
        let mut client = app.client();
        client
            .post_plain_form("/password/forgot", &format!("email={email}"))
            .await
            .assert_redirect("/password/code");
        client
    }

    #[tokio::test]
    async fn starts_over_without_the_email_cookie() {
        let app = crate::test_app().await;
        app.post_plain_form("/password/code", "code=ABC234")
            .await
            .assert_redirect("/password/forgot");
    }

    #[tokio::test]
    async fn rejects_wrong_codes_and_sign_in_codes() {
        let app = crate::test_app().await;
        let mut client = client_with_email(&app, "usr_member@example.test").await;

        client
            .post_plain_form("/password/code", "code=")
            .await
            .assert_unprocessable()
            .assert_contains("Enter the code from the email.");

        client
            .post_plain_form("/password/code", "code=ZZZZZ9")
            .await
            .assert_unprocessable()
            .assert_contains("That code is incorrect or has expired.");

        // A sign-in code for the same address does not unlock a reset.
        let sign_in = app
            .ctx
            .auth
            .issue_magic_link("usr_member@example.test", "login", 15)
            .await
            .unwrap();
        let res = client
            .post_plain_form("/password/code", &format!("code={}", sign_in.code))
            .await;
        res.assert_unprocessable();
        assert!(res.cookie("beacon_password_reset").is_none());
    }

    #[tokio::test]
    async fn a_valid_code_grants_a_reset_once() {
        let app = crate::test_app().await;
        let mut client = client_with_email(&app, "usr_member@example.test").await;
        let issued = app
            .ctx
            .auth
            .issue_magic_link("usr_member@example.test", "password_reset", 15)
            .await
            .unwrap();

        let res = client
            .post_plain_form(
                "/password/code",
                &format!("code={}", issued.code.to_lowercase()),
            )
            .await;
        res.assert_redirect("/password/new");
        assert!(res.cookie("beacon_password_reset").is_some());
        assert!(client.cookie("beacon_password_reset_email").is_none());

        // The email cookie is gone, so replaying the code starts over.
        client
            .post_plain_form("/password/code", &format!("code={}", issued.code))
            .await
            .assert_redirect("/password/forgot");
    }

    #[tokio::test]
    async fn codes_for_unknown_addresses_never_match() {
        let app = crate::test_app().await;
        let mut client = client_with_email(&app, "nobody@example.test").await;
        client
            .post_plain_form("/password/code", "code=ABC234")
            .await
            .assert_unprocessable();
    }
}
