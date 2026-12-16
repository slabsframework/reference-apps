use std::collections::BTreeMap;

use axum::{
    extract::State,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use super::_helpers::{remembered_email, render_code_page};

pub fn slab() -> SlabDef {
    SlabDef::get("/password/code", handle)
        .name("password_resets.show_code")
        .summary("Ask for the password reset code sent to the remembered email address")
        .public()
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Response> {
    let Some(email) = remembered_email(&ctx, &jar) else {
        return Ok(Redirect::to(crate::routes::password_resets::show_forgot()).into_response());
    };
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let page = render_code_page(&ctx, &jar, flash.as_ref(), &email, &BTreeMap::new()).await?;
    Ok((jar, page).into_response())
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn sends_visitors_without_an_email_back_to_the_first_step() {
        let app = crate::test_app().await;
        app.get("/password/code")
            .await
            .assert_redirect("/password/forgot");
    }

    #[tokio::test]
    async fn shows_the_code_form_for_the_remembered_email() {
        let app = crate::test_app().await;
        let mut client = app.client();
        client
            .post_plain_form("/password/forgot", "email=nobody@example.test")
            .await;
        let html = client.get("/password/code").await.assert_ok().text();
        assert!(html.contains("<title>Enter your reset code · "));
        assert!(html.contains("nobody@example.test"));
        assert!(html.contains("inputmode=\"numeric\" autocomplete=\"one-time-code\""));
        assert!(html.contains("action=\"/password/code\""));
        assert!(html.contains("name=\"resend\" value=\"1\""));
        assert!(html.contains("Use a different email address"));
    }
}
