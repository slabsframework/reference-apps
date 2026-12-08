use std::collections::BTreeMap;

use axum::{
    extract::State,
    http::{HeaderMap, Method, Uri},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{apply_bound_session, bind_session_in_tx};
use crate::discovered_slabs::_passwords::{
    replace_password_in_tx, validate_new_password, PasswordAccount, PasswordEvent,
};

use super::_helpers::{
    render_change_password_form, render_change_password_page, ChangePasswordForm,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/account/password", handle)
        .name("settings.update_password")
        .summary(
            "Change the signed-in user's password after verifying the current one, sign out their other sessions, and email them a notice",
        )
}

// No `Debug` derive, so the passwords cannot end up in logs through `{:?}`.
#[derive(Deserialize)]
struct UpdatePasswordInput {
    #[serde(default)]
    csrf_token: String,
    #[serde(default)]
    current_password: String,
    #[serde(default)]
    new_password: String,
    #[serde(default)]
    confirm_password: String,
    /// Checkbox: `"1"` when the user also wants their personal access tokens deleted.
    #[serde(default)]
    revoke_tokens: String,
}

async fn error_response(
    ctx: &AppCtx,
    headers: &HeaderMap,
    jar: &CookieJar,
    session: &Session,
    form: &ChangePasswordForm<'_>,
    errors: &BTreeMap<String, Vec<String>>,
) -> Response {
    let csrf_token = html::action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        crate::routes::settings::update_password(),
    );
    let partial = render_change_password_form(form, &csrf_token, errors);
    let full_page = render_change_password_page(ctx, jar, session, None, form, errors).await;
    htmx::form_error_response(headers, partial, full_page)
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    uri: Uri,
    jar: CookieJar,
    SlabForm(input): SlabForm<UpdatePasswordInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    // Every attempt counts, so a stolen session cannot be used to guess the current password.
    ctx.rate_limit
        .check_in("password_change_ip", &ip, 30, 300)?;
    ctx.rate_limit
        .check_in("password_change_user", &session.user_id, 10, 300)?;
    html::verify_action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        uri.path(),
        &input.csrf_token,
    )?;

    let (email, stored_hash): (String, String) =
        sqlx::query_as("SELECT email, password_hash FROM users WHERE id = ?")
            .bind(&session.user_id)
            .fetch_optional(ctx.db.reader())
            .await?
            .ok_or_else(|| SlabError::not_found("Account not found."))?;
    let revoke_tokens = input.revoke_tokens == "1";

    let mut v = Validate::new();
    if input.current_password.is_empty() {
        v.push("current_password", "Enter your current password.");
    } else if !ctx
        .auth
        .verify_password(&input.current_password, &stored_hash)
        .await?
    {
        v.push("current_password", "Current password is incorrect.");
    }
    validate_new_password(&mut v, &input.new_password, &input.confirm_password);
    if !v.errors().contains_key("new_password") && input.new_password == input.current_password {
        v.push(
            "new_password",
            "Choose a password that is different from your current one.",
        );
    }
    if !v.is_empty() {
        let token_count = ctx
            .auth
            .count_active_access_tokens(&session.user_id)
            .await?;
        let form = ChangePasswordForm {
            email: &email,
            token_count,
            revoke_tokens,
        };
        return Ok(error_response(&ctx, &headers, &jar, &session, &form, v.errors()).await);
    }

    // Hash before opening the write transaction so Argon2id never holds the writer lock.
    let new_hash = ctx.auth.hash_password(&input.new_password).await?;

    let mut tx = ctx.db.begin().await?;
    let replaced = replace_password_in_tx(
        &ctx,
        &mut tx,
        &PasswordAccount {
            user_id: &session.user_id,
            email: &email,
            current_hash: &stored_hash,
        },
        &new_hash,
        revoke_tokens,
        PasswordEvent::Changed,
    )
    .await?;
    // `replace_password_in_tx` revoked the current session too; keep this browser signed in.
    let bound =
        bind_session_in_tx(&ctx, &mut tx, &jar, &session.user_id, &session.role, None).await?;
    tx.commit().await?;

    let mut message = String::from("Password changed.");
    if replaced.sessions_revoked > 1 {
        message.push_str(" Your other devices were signed out.");
    }
    if revoke_tokens {
        message.push_str(" Your personal access tokens were deleted.");
    }
    let jar = apply_bound_session(&ctx, jar, bound);
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success(message),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use slabs::prelude::*;

    const OLD: &str = "old-password-123";
    const NEW: &str = "new-password-456";

    async fn set_password(app: &slabs::test::TestApp, user_id: &str, password: &str) {
        let hash = app.ctx.auth.hash_password(password).await.unwrap();
        sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
            .bind(hash)
            .bind(user_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
    }

    async fn stored_hash(app: &slabs::test::TestApp, user_id: &str) -> String {
        let (hash,): (String,) = sqlx::query_as("SELECT password_hash FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        hash
    }

    async fn session_and_csrf(app: &slabs::test::TestApp, user_id: &str) -> (String, String) {
        let (session, cookie) = app
            .ctx
            .auth
            .create_session(user_id, "member", 7)
            .await
            .unwrap();
        let cookie_hdr = format!("{}={}", cookie.name(), cookie.value());
        (
            cookie_hdr,
            html::action_token(
                &app.ctx.auth,
                &session.id,
                &axum::http::Method::POST,
                "/account/password",
            ),
        )
    }

    fn form(csrf: &str, current: &str, new: &str, confirm: &str) -> String {
        format!(
            "csrf_token={csrf}&current_password={current}&new_password={new}&confirm_password={confirm}"
        )
    }

    #[tokio::test]
    async fn requires_session_and_csrf_token() {
        let app = crate::test_app().await;
        set_password(&app, "usr_member", OLD).await;

        app.post_plain_form("/account/password", &form("x", OLD, NEW, NEW))
            .await
            .assert_unauthorized();

        let (cookie, _csrf) = session_and_csrf(&app, "usr_member").await;
        app.post_plain_form_with_cookie("/account/password", &cookie, &form("", OLD, NEW, NEW))
            .await
            .assert_forbidden();
        app.post_plain_form_with_cookie(
            "/account/password",
            &cookie,
            &form("invalid", OLD, NEW, NEW),
        )
        .await
        .assert_forbidden();

        assert!(app
            .ctx
            .auth
            .verify_password(OLD, &stored_hash(&app, "usr_member").await)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn rejects_wrong_current_password_and_mismatched_or_reused_passwords() {
        let app = crate::test_app().await;
        set_password(&app, "usr_member", OLD).await;
        let before = stored_hash(&app, "usr_member").await;
        let (cookie, csrf) = session_and_csrf(&app, "usr_member").await;

        // Wrong current password: plain submissions get the full page back.
        let wrong = app
            .post_plain_form_with_cookie(
                "/account/password",
                &cookie,
                &form(&csrf, "not-my-password", NEW, NEW),
            )
            .await;
        wrong
            .assert_unprocessable()
            .assert_contains("<!DOCTYPE html>")
            .assert_contains("Current password is incorrect.")
            .assert_contains("id=\"change-password-current-error\"");
        let wrong_html = wrong.text();
        assert!(!wrong_html.contains("not-my-password"));
        assert!(!wrong_html.contains(NEW));
        // The first invalid field receives focus.
        assert!(wrong_html.contains("autofocus aria-invalid=\"true\""));

        // Mismatched confirmation: HTMX submissions get only the form back.
        let mismatch = app
            .post_form_with_cookie(
                "/account/password",
                &cookie,
                &form(&csrf, OLD, NEW, "new-password-999"),
            )
            .await;
        mismatch
            .assert_unprocessable()
            .assert_contains("id=\"change-password-form\"")
            .assert_contains("The new passwords do not match.");
        assert!(!mismatch.text().contains("<!DOCTYPE html>"));
        assert!(!mismatch.text().contains("Current password is incorrect."));

        app.post_form_with_cookie(
            "/account/password",
            &cookie,
            &form(&csrf, OLD, "short", "short"),
        )
        .await
        .assert_unprocessable()
        .assert_contains("Use 8 to 128 characters.");

        app.post_form_with_cookie("/account/password", &cookie, &form(&csrf, OLD, OLD, OLD))
            .await
            .assert_unprocessable()
            .assert_contains("Choose a password that is different from your current one.");

        app.post_form_with_cookie("/account/password", &cookie, &form(&csrf, "", NEW, NEW))
            .await
            .assert_unprocessable()
            .assert_contains("Enter your current password.");

        assert_eq!(stored_hash(&app, "usr_member").await, before);
        let audits = app.audit_entries(20).await;
        assert!(!audits
            .iter()
            .any(|a| a.action == "account.password_changed"));
        // A rejected change sends no email.
        assert!(app.enqueued_jobs().await.is_empty());
    }

    #[tokio::test]
    async fn changes_password_rotates_session_and_signs_out_other_sessions() {
        let app = crate::test_app().await;
        set_password(&app, "usr_member", OLD).await;
        let (cookie, csrf) = session_and_csrf(&app, "usr_member").await;
        let other_device = app.acting_as("usr_member", "member").await;
        let bystander = app.acting_as("usr_admin", "admin").await;
        let pat = app
            .ctx
            .auth
            .issue_access_token("usr_member", "member", "CI token", "read")
            .await
            .unwrap();
        app.ctx
            .auth
            .issue_magic_link("usr_member@example.test", "login", 15)
            .await
            .unwrap();

        let res = app
            .post_plain_form_with_cookie("/account/password", &cookie, &form(&csrf, OLD, NEW, NEW))
            .await;
        res.assert_redirect("/account");
        let new_cookie_hdr = res.session_cookie().expect("fresh session cookie");
        assert_ne!(new_cookie_hdr, cookie);

        // The stored value is a new Argon2id PHC string, never the plaintext.
        let hash = stored_hash(&app, "usr_member").await;
        assert!(hash.starts_with("$argon2id$"));
        assert!(!hash.contains(NEW));
        assert!(app.ctx.auth.verify_password(NEW, &hash).await.unwrap());
        assert!(!app.ctx.auth.verify_password(OLD, &hash).await.unwrap());

        // Old sessions stop working; the fresh one and other users keep working.
        app.get_with_cookie("/account", &cookie)
            .await
            .assert_unauthorized();
        app.get_with_cookie("/account", &other_device)
            .await
            .assert_unauthorized();
        app.get_with_cookie("/account", &new_cookie_hdr)
            .await
            .assert_ok();
        app.get_with_cookie("/account", &bystander)
            .await
            .assert_ok();

        // Personal access tokens survive; unused sign-in links do not.
        let (pat_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_access_tokens WHERE id = ?")
                .bind(&pat.id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(pat_count, 1);
        let (link_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_magic_links WHERE email = ?")
                .bind("usr_member@example.test")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(link_count, 0);

        let audits = app.audit_entries(20).await;
        let entry = audits
            .iter()
            .find(|a| a.action == "account.password_changed")
            .expect("audit entry");
        assert_eq!(entry.target_id, "usr_member");

        // The user gets one notice email, and it never contains a password.
        let jobs = app.enqueued_jobs().await;
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].job_name, "send_alert_email");
        assert!(!jobs[0].payload_json.contains(OLD));
        assert!(!jobs[0].payload_json.contains(NEW));
        let payload: serde_json::Value = serde_json::from_str(&jobs[0].payload_json).unwrap();
        assert_eq!(payload["to"], "usr_member@example.test");
        assert_eq!(
            payload["subject"],
            "Your Beacon Probes password was changed"
        );
        assert_eq!(payload["cta_url"], "/password/forgot");
        let body = payload["body"].as_str().unwrap();
        assert!(body
            .contains("The password for usr_member@example.test on Beacon Probes was changed on "));
        assert!(body.contains("If you did not make this change"));
        assert!(!body.contains("deleted your personal access tokens"));

        // Signing in uses the new password.
        app.post_plain_form(
            "/login",
            &format!("email=usr_member@example.test&password={NEW}"),
        )
        .await
        .assert_redirect("/dashboard");
        app.post_plain_form(
            "/login",
            &format!("email=usr_member@example.test&password={OLD}"),
        )
        .await
        .assert_unprocessable();
    }

    #[tokio::test]
    async fn ticking_the_checkbox_also_deletes_personal_access_tokens() {
        let app = crate::test_app().await;
        set_password(&app, "usr_member", OLD).await;
        let (cookie, csrf) = session_and_csrf(&app, "usr_member").await;
        for name in ["CI token", "Deploy token"] {
            app.ctx
                .auth
                .issue_access_token("usr_member", "member", name, "write")
                .await
                .unwrap();
        }
        let other_user_pat = app
            .ctx
            .auth
            .issue_access_token("usr_admin", "admin", "Admin token", "read")
            .await
            .unwrap();
        let token_count = |user_id: &'static str| {
            let db = app.ctx.db.reader().clone();
            async move {
                let (count,): (i64,) =
                    sqlx::query_as("SELECT COUNT(*) FROM slabs_access_tokens WHERE user_id = ?")
                        .bind(user_id)
                        .fetch_one(&db)
                        .await
                        .unwrap();
                count
            }
        };

        // A rejected submission keeps the box ticked and deletes nothing.
        let rejected = app
            .post_form_with_cookie(
                "/account/password",
                &cookie,
                &format!("{}&revoke_tokens=1", form(&csrf, OLD, NEW, "mismatch-000")),
            )
            .await;
        rejected
            .assert_unprocessable()
            .assert_contains("Also delete my 2 personal access tokens");
        let html = rejected.text();
        let checkbox = html.find("name=\"revoke_tokens\"").unwrap();
        let tag_start = html[..checkbox].rfind('<').unwrap();
        let tag_end = checkbox + html[checkbox..].find('>').unwrap();
        assert!(html[tag_start..tag_end].contains("checked"));
        assert_eq!(token_count("usr_member").await, 2);

        let res = app
            .post_plain_form_with_cookie(
                "/account/password",
                &cookie,
                &format!("{}&revoke_tokens=1", form(&csrf, OLD, NEW, NEW)),
            )
            .await;
        res.assert_redirect("/account");
        assert_eq!(token_count("usr_member").await, 0);
        // Another user's token is untouched.
        assert_eq!(token_count("usr_admin").await, 1);
        let (other_pat,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_access_tokens WHERE id = ?")
                .bind(&other_user_pat.id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(other_pat, 1);

        let audits = app.audit_entries(20).await;
        let entry = audits
            .iter()
            .find(|a| a.action == "account.password_changed")
            .expect("audit entry");
        assert!(entry.metadata_json.contains("\"tokens_deleted\":2"));

        let jobs = app.enqueued_jobs().await;
        let payload: serde_json::Value = serde_json::from_str(&jobs[0].payload_json).unwrap();
        assert!(payload["body"]
            .as_str()
            .unwrap()
            .contains("Beacon Probes also deleted your personal access tokens."));

        // The flash message on the Account page says the tokens are gone.
        let new_cookie = res.session_cookie().expect("fresh session cookie");
        let flash = res.cookie("slabs_flash").expect("flash cookie");
        app.get_with_cookie("/account", &format!("{new_cookie}; {flash}"))
            .await
            .assert_ok()
            .assert_contains("Your personal access tokens were deleted.");
    }

    #[tokio::test]
    async fn htmx_success_redirects_with_hx_redirect() {
        let app = crate::test_app().await;
        set_password(&app, "usr_member", OLD).await;
        let (cookie, csrf) = session_and_csrf(&app, "usr_member").await;

        let res = app
            .post_form_with_cookie("/account/password", &cookie, &form(&csrf, OLD, NEW, NEW))
            .await;
        res.assert_ok().assert_header("hx-redirect", "/account");
        assert!(res.session_cookie().is_some());
    }

    #[tokio::test]
    async fn rate_limits_repeated_attempts_per_user() {
        let app = crate::test_app().await;
        let (cookie, csrf) = session_and_csrf(&app, "usr_member").await;

        for _ in 0..10 {
            app.post_form_with_cookie("/account/password", &cookie, &form(&csrf, "", NEW, NEW))
                .await
                .assert_unprocessable();
        }
        let limited = app
            .post_form_with_cookie("/account/password", &cookie, &form(&csrf, "", NEW, NEW))
            .await;
        limited.assert_status(StatusCode::TOO_MANY_REQUESTS);
    }
}
