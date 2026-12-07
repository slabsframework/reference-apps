use std::collections::BTreeMap;

use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use super::_helpers::{remembered_email, render_forgot_page};

pub fn slab() -> SlabDef {
    SlabDef::get("/password/forgot", handle)
        .name("password_resets.show_forgot")
        .summary("Ask for the email address that should receive a password reset code")
        .public()
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);

    // Prefill the address from an earlier step, or from the signed-in account.
    let email = match remembered_email(&ctx, &jar) {
        Some(email) => email,
        None => match ctx.auth.optional_session(&jar).await? {
            Some(session) => sqlx::query_as::<_, (String,)>("SELECT email FROM users WHERE id = ?")
                .bind(&session.user_id)
                .fetch_optional(ctx.db.reader())
                .await?
                .map(|(email,)| email)
                .unwrap_or_default(),
            None => String::new(),
        },
    };

    let page = render_forgot_page(&ctx, &jar, flash.as_ref(), &email, &BTreeMap::new()).await?;
    Ok((jar, page))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn renders_the_email_form_for_visitors() {
        let app = crate::test_app().await;
        let html = app.get("/password/forgot").await.assert_ok().text();
        assert!(html.contains("<title>Reset your password · "));
        assert!(html.contains("action=\"/password/forgot\""));
        assert!(html.contains("name=\"email\""));
        assert!(html.contains("value=\"\""));
        assert!(html.contains("Email me a code"));
        assert!(html.contains("href=\"/login\""));
    }

    #[tokio::test]
    async fn prefills_the_signed_in_users_email() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_member", "member").await;
        app.get_with_cookie("/password/forgot", &cookie)
            .await
            .assert_ok()
            .assert_contains("value=\"usr_member@example.test\"");
    }
}
