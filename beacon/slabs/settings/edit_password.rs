use std::collections::BTreeMap;

use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use super::_helpers::{render_change_password_page, ChangePasswordForm};
use crate::discovered_slabs::_passwords::count_active_tokens;

pub fn slab() -> SlabDef {
    SlabDef::get("/account/password", handle)
        .name("settings.edit_password")
        .summary("Change-password page for when the Account page dialog cannot open")
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);

    let (email,): (String,) = sqlx::query_as("SELECT email FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await?
        .ok_or_else(|| SlabError::not_found("Account not found."))?;
    let token_count =
        count_active_tokens(ctx.db.reader(), &session.user_id, &ctx.clock.now_rfc3339()).await?;

    let form = ChangePasswordForm {
        email: &email,
        token_count,
        revoke_tokens: false,
    };
    let page = render_change_password_page(
        &ctx,
        &jar,
        &session,
        flash.as_ref(),
        &form,
        &BTreeMap::new(),
    )
    .await;
    Ok((jar, page))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn change_password_page_requires_session_and_renders_the_form() {
        let app = crate::test_app().await;

        app.get("/account/password").await.assert_unauthorized();

        let cookie = app.acting_as("usr_member", "member").await;
        let page = app.get_with_cookie("/account/password", &cookie).await;
        page.assert_ok()
            .assert_contains("<title>Change password · ")
            .assert_contains("<!DOCTYPE html>")
            .assert_contains("id=\"change-password-form\"")
            .assert_contains("action=\"/account/password\"")
            .assert_contains("name=\"csrf_token\"")
            .assert_contains("autocomplete=\"current-password\"")
            .assert_contains("name=\"new_password\"")
            .assert_contains("data-password-confirm=\"change-password-new\"")
            .assert_contains("form=\"change-password-form\"")
            .assert_contains("href=\"/account\"");

        // The username field helps password managers but is never submitted.
        let html = page.text();
        let username = html
            .find("autocomplete=\"username\"")
            .expect("username field");
        let tag_start = html[..username].rfind('<').expect("input start");
        let tag_end = username + html[username..].find('>').expect("input end");
        let tag = &html[tag_start..tag_end];
        assert!(tag.contains("value=\"usr_member@example.test\""));
        assert!(!tag.contains("name="));

        // Without tokens there is nothing to delete, so the checkbox stays hidden.
        assert!(!html.contains("name=\"revoke_tokens\""));

        // The account menu marks Account as the current section.
        assert!(html.contains("aria-current=\"page\">Account</a>"));
    }

    #[tokio::test]
    async fn offers_to_delete_tokens_when_the_user_has_some() {
        let app = crate::test_app().await;
        for name in ["CI token", "Deploy token"] {
            app.ctx
                .auth
                .issue_access_token("usr_member", "member", name, "read")
                .await
                .unwrap();
        }

        let cookie = app.acting_as("usr_member", "member").await;
        let html = app
            .get_with_cookie("/account/password", &cookie)
            .await
            .assert_ok()
            .text();
        assert!(html.contains("name=\"revoke_tokens\""));
        assert!(html.contains("Also delete my 2 personal access tokens"));
        // Unticked by default, so a routine change leaves integrations running.
        let checkbox = html.find("name=\"revoke_tokens\"").unwrap();
        let tag_start = html[..checkbox].rfind('<').unwrap();
        let tag_end = checkbox + html[checkbox..].find('>').unwrap();
        assert!(!html[tag_start..tag_end].contains("checked"));
    }
}
