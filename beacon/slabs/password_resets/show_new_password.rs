use std::collections::BTreeMap;

use axum::{
    extract::State,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use super::_helpers::{load_grant, render_new_password_page, NewPasswordForm};
use crate::discovered_slabs::_passwords::count_active_tokens;

pub fn slab() -> SlabDef {
    SlabDef::get("/password/new", handle)
        .name("password_resets.show_new_password")
        .summary("Ask for a new password after a reset code was verified in this browser")
        .public()
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Response> {
    let Some(grant) = load_grant(&ctx, &jar).await? else {
        return Ok(Redirect::to(crate::routes::password_resets::show_forgot()).into_response());
    };
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let token_count =
        count_active_tokens(ctx.db.reader(), &grant.user_id, &ctx.clock.now_rfc3339()).await?;
    let form = NewPasswordForm {
        email: &grant.email,
        token_count,
        revoke_tokens: false,
        email_verified: grant.email_verified,
    };
    let page =
        render_new_password_page(&ctx, &jar, flash.as_ref(), &form, &BTreeMap::new()).await?;
    Ok((jar, page).into_response())
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn requires_a_verified_code() {
        let app = crate::test_app().await;
        app.get("/password/new")
            .await
            .assert_redirect("/password/forgot");

        // A forged grant cookie is ignored.
        app.get_with_cookie("/password/new", "beacon_password_reset=usr_member:abc")
            .await
            .assert_redirect("/password/forgot");
    }

    #[tokio::test]
    async fn renders_the_new_password_form_after_a_verified_code() {
        let app = crate::test_app().await;
        app.ctx
            .auth
            .issue_access_token("usr_member", "member", "CI token", "read")
            .await
            .unwrap();
        let mut client = app.client();
        client
            .post_plain_form("/password/forgot", "email=usr_member@example.test")
            .await;
        let issued = app
            .ctx
            .auth
            .issue_magic_link("usr_member@example.test", "password_reset", 15)
            .await
            .unwrap();
        client
            .post_plain_form("/password/code", &format!("code={}", issued.code))
            .await
            .assert_redirect("/password/new");

        let html = client.get("/password/new").await.assert_ok().text();
        assert!(html.contains("<title>Choose a new password · "));
        assert!(html.contains("usr_member@example.test"));
        assert!(html.contains("action=\"/password/new\""));
        assert!(html.contains("autocomplete=\"new-password\""));
        assert!(html.contains("data-password-confirm=\"reset-password-new\""));
        assert!(html.contains("Also delete my personal access token"));
        assert!(!html.contains("current-password"));
    }
}
