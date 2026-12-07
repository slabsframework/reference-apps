use axum::{extract::State, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{
    apply_bound_session, bind_session_in_tx, webhook_scope_for_org, DEFAULT_ORGANIZATION_ID,
};

const MAGIC_LINK_PURPOSE: &str = "login";
/// Not a valid Argon2id hash, so password sign-in to a reclaimed account always fails.
const UNUSABLE_PASSWORD_HASH: &str = "!";

pub fn slab() -> SlabDef {
    SlabDef::post("/auth/magic-link/verify", handle)
        .name("auth.consume_magic_link")
        .summary("Verify a passwordless sign-in code and establish a browser session")
        .public()
}

#[derive(Debug, Deserialize)]
struct VerifyInput {
    #[serde(default)]
    email: String,
    #[serde(default)]
    code: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    SlabForm(input): SlabForm<VerifyInput>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_lowercase();
    let code = input.code.trim();

    let mut v = Validate::new();
    v.email("email", &email);
    v.required("code", code);
    v.finish()?;

    ctx.rate_limit.check_in("magic_verify_ip", &ip, 15, 300)?;
    ctx.rate_limit
        .check_in("magic_verify_email", &email, 10, 300)?;

    let consumed = ctx
        .auth
        .consume_magic_link(&email, MAGIC_LINK_PURPOSE, code)
        .await?;

    let Some(consumed) = consumed else {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            jar,
            crate::routes::auth::show_login(),
            &Flash::error("Invalid or expired sign-in code."),
        ));
    };

    let user: Option<(String, String)> =
        sqlx::query_as("SELECT id, role FROM users WHERE email = ?")
            .bind(&consumed.email)
            .fetch_optional(ctx.db.reader())
            .await?;

    let Some((user_id, role)) = user else {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            jar,
            crate::routes::auth::show_login(),
            &Flash::error("Invalid or expired sign-in code."),
        ));
    };

    let signed_in_as_user = ctx
        .auth
        .optional_session(&jar)
        .await?
        .is_some_and(|session| session.user_id == user_id);

    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;
    let first_verification = sqlx::query(
        "UPDATE users SET email_verified_at = ? WHERE id = ? AND email_verified_at IS NULL",
    )
    .bind(&now)
    .bind(&user_id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    // This code is the first proof that someone controls the address. Unless the same browser is
    // already signed in to the account, its password may have been set by someone else who signed
    // up with this email first. Remove that password and end every other session and token.
    let reclaimed = first_verification && !signed_in_as_user;
    let mut removed_webhooks = 0;
    if reclaimed {
        sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
            .bind(UNUSABLE_PASSWORD_HASH)
            .bind(&user_id)
            .execute(&mut *tx)
            .await?;
        ctx.auth
            .revoke_all_for_user_in_tx(&mut tx, &user_id)
            .await?;
        // Webhooks in organizations this account created were added before anyone proved
        // control of the address, so they may send incident events to someone else.
        let created_orgs: Vec<(String,)> =
            sqlx::query_as("SELECT id FROM organizations WHERE created_by = ? AND id != ?")
                .bind(&user_id)
                .bind(DEFAULT_ORGANIZATION_ID)
                .fetch_all(&mut *tx)
                .await?;
        for (org_id,) in &created_orgs {
            removed_webhooks += ctx
                .webhooks
                .delete_for_scope_in_tx(&mut tx, webhook_scope_for_org(org_id))
                .await?;
        }
    }
    let bound = bind_session_in_tx(&ctx, &mut tx, &jar, &user_id, &role, None).await?;
    tx.commit().await?;

    let flash = if reclaimed && removed_webhooks > 0 {
        let webhooks = if removed_webhooks == 1 {
            "1 webhook".to_string()
        } else {
            format!("{removed_webhooks} webhooks")
        };
        Flash::success(format!(
            "Signed in and email verified. This address was not confirmed until now, so we \
             removed the account password and {webhooks} set up before it. Sign in with an \
             email code from now on."
        ))
    } else if reclaimed {
        Flash::success(
            "Signed in and email verified. This address was not confirmed until now, so we \
             removed the account password. Sign in with an email code from now on.",
        )
    } else {
        Flash::success("Signed in.")
    };

    let destination = if bound.organization_count == 1 {
        crate::routes::status::show_status()
    } else {
        crate::routes::organizations::list_organizations()
    };
    let jar = apply_bound_session(&ctx, jar, bound);
    Ok(htmx::flash_redirect(&ctx.auth, jar, destination, &flash))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::*;
    use std::time::Duration;

    async fn seed_user(app: &slabs::test::TestApp, email: &str) {
        let user_id = id::new("usr");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at)
             VALUES (?, ?, 'Responder', 'unused-hash', 'member', ?)",
        )
        .bind(&user_id)
        .bind(email)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at)
             VALUES ('org_beacon', ?, 'member', ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn consumes_valid_code_once_and_blocks_replay() {
        let app = crate::test_app().await;
        seed_user(&app, "magic@example.com").await;

        let issued = app
            .ctx
            .auth
            .issue_magic_link("magic@example.com", "login", 15)
            .await
            .unwrap();

        let body = format!("email=magic@example.com&code={}", issued.code);
        let ok = app.post_form("/auth/magic-link/verify", &body).await;
        ok.assert_redirect("/dashboard");
        assert!(ok.session_cookie().is_some());

        let replay = app.post_form("/auth/magic-link/verify", &body).await;
        replay.assert_redirect("/login");
        assert!(replay.session_cookie().is_none());
    }

    async fn user_auth_state(
        app: &slabs::test::TestApp,
        email: &str,
    ) -> (String, Option<String>, i64) {
        sqlx::query_as(
            "SELECT u.password_hash, u.email_verified_at, \
                    (SELECT COUNT(*) FROM slabs_sessions s WHERE s.user_id = u.id) \
             FROM users u WHERE u.email = ?",
        )
        .bind(email)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn first_code_sign_in_reclaims_account_from_earlier_password_and_sessions() {
        let app = crate::test_app().await;
        seed_user(&app, "claimed@example.com").await;
        let (user_id,): (String,) =
            sqlx::query_as("SELECT id FROM users WHERE email = 'claimed@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let earlier_hash = app
            .ctx
            .auth
            .hash_password("squatter-password-1")
            .await
            .unwrap();
        sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
            .bind(&earlier_hash)
            .bind(&user_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        // Someone who signed up with this address before its owner holds a live session and
        // added a webhook to the organization the account created.
        app.acting_as(&user_id, "member").await;
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at, created_by) \
             VALUES ('org_squat', 'Squat', 'squat', ?, ?)",
        )
        .bind(app.ctx.clock.now_rfc3339())
        .bind(&user_id)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        let actions = vec!["incident.created".to_string()];
        for scope in ["org_squat", "global"] {
            app.ctx
                .webhooks
                .scoped(scope)
                .register("Hook", "https://hooks.example.com/beacon", &actions)
                .await
                .unwrap();
        }

        let issued = app
            .ctx
            .auth
            .issue_magic_link("claimed@example.com", "login", 15)
            .await
            .unwrap();
        let body = format!("email=claimed@example.com&code={}", issued.code);
        let res = app.post_form("/auth/magic-link/verify", &body).await;
        res.assert_redirect("/dashboard");
        assert!(res.session_cookie().is_some());

        let (hash, verified_at, sessions) = user_auth_state(&app, "claimed@example.com").await;
        assert_eq!(hash, super::UNUSABLE_PASSWORD_HASH);
        assert!(verified_at.is_some());
        assert_eq!(sessions, 1, "only the new session survives");
        assert!(app
            .ctx
            .webhooks
            .scoped("org_squat")
            .list()
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            app.ctx
                .webhooks
                .scoped("global")
                .list()
                .await
                .unwrap()
                .len(),
            1,
            "webhooks in organizations the account did not create stay"
        );
        app.post_form(
            "/login",
            "email=claimed@example.com&password=squatter-password-1",
        )
        .await
        .assert_contains("Invalid email or password.");
    }

    #[tokio::test]
    async fn code_entered_while_signed_in_verifies_and_keeps_password() {
        let app = crate::test_app().await;
        seed_user(&app, "owner@example.com").await;
        let (user_id,): (String,) =
            sqlx::query_as("SELECT id FROM users WHERE email = 'owner@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let cookie = app.acting_as(&user_id, "member").await;

        let issued = app
            .ctx
            .auth
            .issue_magic_link("owner@example.com", "login", 15)
            .await
            .unwrap();
        let body = format!("email=owner@example.com&code={}", issued.code);
        app.post_form_with_cookie("/auth/magic-link/verify", &cookie, &body)
            .await
            .assert_redirect("/dashboard");

        let (hash, verified_at, _) = user_auth_state(&app, "owner@example.com").await;
        assert_eq!(hash, "unused-hash");
        assert!(verified_at.is_some());
    }

    #[tokio::test]
    async fn rejects_expired_code_after_advancing_clock() {
        let app = crate::test_app().await;
        seed_user(&app, "expired@example.com").await;

        let issued = app
            .ctx
            .auth
            .issue_magic_link("expired@example.com", "login", 15)
            .await
            .unwrap();

        app.advance_time(Duration::from_secs(16 * 60));

        let body = format!("email=expired@example.com&code={}", issued.code);
        let expired = app.post_form("/auth/magic-link/verify", &body).await;
        expired.assert_redirect("/login");
        assert!(expired.session_cookie().is_none());
    }

    #[tokio::test]
    async fn zero_organization_user_lands_on_organizations_after_magic_link() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at)
             VALUES (?, 'noorg@example.com', 'No Org', 'unused-hash', 'member', ?)",
        )
        .bind(id::new("usr"))
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let issued = app
            .ctx
            .auth
            .issue_magic_link("noorg@example.com", "login", 15)
            .await
            .unwrap();

        let body = format!("email=noorg@example.com&code={}", issued.code);
        app.post_form("/auth/magic-link/verify", &body)
            .await
            .assert_redirect("/organizations");
    }
}
