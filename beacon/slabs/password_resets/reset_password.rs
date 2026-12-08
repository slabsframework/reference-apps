use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::{
    clear_grant, load_grant, render_new_password_page, start_over, NewPasswordForm,
};
use crate::discovered_slabs::_organizations::{mark_email_verified_in_tx, reclaim_account_in_tx};
use crate::discovered_slabs::_passwords::{
    replace_password_in_tx, validate_new_password, PasswordAccount, PasswordEvent,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/password/new", handle)
        .name("password_resets.reset_password")
        .summary(
            "Set a new password after a verified reset code, sign out every session, and email a notice",
        )
        .public()
}

// No `Debug` derive, so the passwords cannot end up in logs through `{:?}`.
#[derive(Deserialize)]
struct ResetPasswordInput {
    #[serde(default)]
    new_password: String,
    #[serde(default)]
    confirm_password: String,
    /// Checkbox: `"1"` when the user also wants their personal access tokens deleted.
    #[serde(default)]
    revoke_tokens: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<ResetPasswordInput>,
) -> SlabResult<Response> {
    let Some(grant) = load_grant(&ctx, &jar).await? else {
        return Ok(start_over(&ctx, &headers, jar));
    };
    ctx.rate_limit
        .check_in("password_reset_set_ip", &ip, 30, 300)?;
    ctx.rate_limit
        .check_in("password_reset_set_user", &grant.user_id, 10, 300)?;
    let revoke_tokens = input.revoke_tokens == "1";

    let mut v = Validate::new();
    validate_new_password(&mut v, &input.new_password, &input.confirm_password);
    if !v.is_empty() {
        let token_count = ctx.auth.count_active_access_tokens(&grant.user_id).await?;
        let form = NewPasswordForm {
            email: &grant.email,
            token_count,
            revoke_tokens,
            email_verified: grant.email_verified,
        };
        let page = render_new_password_page(&ctx, &jar, None, &form, v.errors()).await?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    }

    // Hash before opening the write transaction so Argon2id never holds the writer lock.
    let new_hash = ctx.auth.hash_password(&input.new_password).await?;

    let mut tx = ctx.db.begin().await?;
    // The reset code proved control of the inbox. If nobody had proved it before, someone
    // else may have registered this address first, so the reset also reclaims the account,
    // as a first sign-in code does.
    let first_verification = mark_email_verified_in_tx(&ctx, &mut tx, &grant.user_id).await?;
    let replaced = replace_password_in_tx(
        &ctx,
        &mut tx,
        &PasswordAccount {
            user_id: &grant.user_id,
            email: &grant.email,
            current_hash: &grant.password_hash,
        },
        &new_hash,
        revoke_tokens || first_verification,
        PasswordEvent::Reset,
    )
    .await?;
    let removed_webhooks = if first_verification {
        reclaim_account_in_tx(&ctx, &mut tx, &grant.user_id).await?
    } else {
        0
    };
    tx.commit().await?;

    // The user signs in with the new password rather than being signed in here,
    // following OWASP's forgot-password guidance.
    let mut message = String::from("Password reset.");
    if first_verification {
        message.push_str(" Your email address is now verified.");
        let deleted: Vec<String> = [
            count_label(replaced.tokens_deleted, "personal access token"),
            count_label(removed_webhooks, "webhook"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !deleted.is_empty() {
            message.push_str(&format!(
                " Nobody had confirmed it before, so we deleted {} set up before now.",
                deleted.join(" and ")
            ));
        }
    } else if replaced.tokens_deleted > 0 {
        message.push_str(" Your personal access tokens were deleted.");
    }
    message.push_str(" Sign in with your new password.");
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        clear_grant(&ctx, jar),
        crate::routes::auth::show_login(),
        &Flash::success(message),
    ))
}

fn count_label(count: u64, noun: &str) -> Option<String> {
    match count {
        0 => None,
        1 => Some(format!("1 {noun}")),
        n => Some(format!("{n} {noun}s")),
    }
}

#[cfg(test)]
mod tests {
    const NEW: &str = "new-password-456";

    /// Walk a client through the email and code steps for `usr_member`.
    async fn verified_client(app: &slabs::test::TestApp) -> slabs::test::TestClient<'_> {
        let mut client = app.client();
        client
            .post_plain_form("/password/forgot", "email=usr_member@example.test")
            .await
            .assert_redirect("/password/code");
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
        client
    }

    fn form(new: &str, confirm: &str) -> String {
        format!("new_password={new}&confirm_password={confirm}")
    }

    async fn stored_hash(app: &slabs::test::TestApp) -> String {
        let (hash,): (String,) =
            sqlx::query_as("SELECT password_hash FROM users WHERE id = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        hash
    }

    #[tokio::test]
    async fn requires_a_verified_code() {
        let app = crate::test_app().await;
        app.post_plain_form("/password/new", &form(NEW, NEW))
            .await
            .assert_redirect("/password/forgot");
        assert_eq!(stored_hash(&app).await, "hash");
    }

    #[tokio::test]
    async fn rejects_short_and_mismatched_passwords() {
        let app = crate::test_app().await;
        let mut client = verified_client(&app).await;

        client
            .post_plain_form("/password/new", &form("short", "short"))
            .await
            .assert_unprocessable()
            .assert_contains("Use 8 to 128 characters.");
        client
            .post_plain_form("/password/new", &form(NEW, "something-else"))
            .await
            .assert_unprocessable()
            .assert_contains("The new passwords do not match.");
        assert_eq!(stored_hash(&app).await, "hash");
    }

    #[tokio::test]
    async fn resets_the_password_signs_out_everywhere_and_works_once() {
        let app = crate::test_app().await;
        let other_device = app.acting_as("usr_member", "member").await;
        app.ctx
            .auth
            .issue_access_token("usr_member", "member", "CI token", "read")
            .await
            .unwrap();
        let mut client = verified_client(&app).await;

        let res = client
            .post_plain_form("/password/new", &form(NEW, NEW))
            .await;
        res.assert_redirect("/login");
        assert!(client.cookie("beacon_password_reset").is_none());
        client
            .get("/login")
            .await
            .assert_contains("Password reset. Sign in with your new password.");

        let hash = stored_hash(&app).await;
        assert!(hash.starts_with("$argon2id$"));
        assert!(app.ctx.auth.verify_password(NEW, &hash).await.unwrap());

        // Every session is gone; the token stays because the box was not ticked.
        app.get_with_cookie("/account", &other_device)
            .await
            .assert_unauthorized();
        let (tokens,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_access_tokens WHERE user_id = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(tokens, 1);

        let audit = app.audit_entries(5).await;
        assert!(audit
            .iter()
            .any(|e| e.action == "account.password_reset" && e.target_id == "usr_member"));

        let jobs = app.enqueued_jobs().await;
        let notice = jobs
            .iter()
            .find(|job| {
                job.payload_json
                    .contains("Your Beacon Probes password was reset")
            })
            .expect("reset notice email");
        let payload: serde_json::Value = serde_json::from_str(&notice.payload_json).unwrap();
        assert_eq!(payload["to"], "usr_member@example.test");
        assert!(payload["body"]
            .as_str()
            .unwrap()
            .contains("Secure your email account"));

        // The new password signs in.
        app.post_plain_form(
            "/login",
            &format!("email=usr_member@example.test&password={NEW}"),
        )
        .await
        .assert_redirect("/dashboard");
    }

    #[tokio::test]
    async fn replaying_the_grant_cookie_after_a_reset_starts_over() {
        let app = crate::test_app().await;
        let mut client = verified_client(&app).await;
        let grant = format!(
            "beacon_password_reset={}",
            client.cookie("beacon_password_reset").unwrap()
        );
        client
            .post_plain_form("/password/new", &form(NEW, NEW))
            .await
            .assert_redirect("/login");

        app.post_plain_form_with_cookie(
            "/password/new",
            &grant,
            &form("another-pass-789", "another-pass-789"),
        )
        .await
        .assert_redirect("/password/forgot");
        assert!(app
            .ctx
            .auth
            .verify_password(NEW, &stored_hash(&app).await)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn ticking_the_checkbox_deletes_personal_access_tokens() {
        let app = crate::test_app().await;
        app.ctx
            .auth
            .issue_access_token("usr_member", "member", "CI token", "read")
            .await
            .unwrap();
        let mut client = verified_client(&app).await;

        client
            .post_plain_form(
                "/password/new",
                &format!("{}&revoke_tokens=1", form(NEW, NEW)),
            )
            .await
            .assert_redirect("/login");
        client
            .get("/login")
            .await
            .assert_contains("Your personal access tokens were deleted.");

        let (tokens,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_access_tokens WHERE user_id = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(tokens, 0);
    }

    #[tokio::test]
    async fn resetting_an_unverified_account_verifies_and_reclaims_it() {
        let app = crate::test_app().await;
        // Someone signed up with this address before its owner did, created an organization
        // with a webhook, and issued a token.
        sqlx::query("UPDATE users SET email_verified_at = NULL WHERE id = 'usr_member'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at, created_by) \
             VALUES ('org_squat', 'Squat', 'squat', ?, 'usr_member')",
        )
        .bind(app.ctx.clock.now_rfc3339())
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        let actions = vec!["incident.created".to_string()];
        app.ctx
            .webhooks
            .scoped("org_squat")
            .register("Hook", "https://hooks.example.com/beacon", &actions)
            .await
            .unwrap();
        app.ctx
            .auth
            .issue_access_token("usr_member", "member", "CI token", "read")
            .await
            .unwrap();
        let mut client = verified_client(&app).await;

        // The page explains the cleanup instead of offering the optional checkbox.
        let page = client.get("/password/new").await.assert_ok().text();
        assert!(page.contains("id=\"reset-password-reclaim-note\""));
        assert!(!page.contains("name=\"revoke_tokens\""));

        client
            .post_plain_form("/password/new", &form(NEW, NEW))
            .await
            .assert_redirect("/login");
        client.get("/login").await.assert_contains(
            "Password reset. Your email address is now verified. Nobody had confirmed it before, \
             so we deleted 1 personal access token and 1 webhook set up before now.",
        );

        let (verified_at,): (Option<String>,) =
            sqlx::query_as("SELECT email_verified_at FROM users WHERE id = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(verified_at.is_some());
        let (tokens,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_access_tokens WHERE user_id = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(tokens, 0);
        assert!(app
            .ctx
            .webhooks
            .scoped("org_squat")
            .list()
            .await
            .unwrap()
            .is_empty());
        // The owner keeps the password they just chose.
        assert!(app
            .ctx
            .auth
            .verify_password(NEW, &stored_hash(&app).await)
            .await
            .unwrap());
    }
}
