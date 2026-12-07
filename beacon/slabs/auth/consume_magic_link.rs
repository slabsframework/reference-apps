use axum::{extract::State, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{apply_bound_session, bind_session_in_tx};

const MAGIC_LINK_PURPOSE: &str = "login";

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

    ctx.rate_limit.check_pair(
        &format!("magic_verify:ip:{ip}"),
        30,
        &format!("magic_verify:email:{email}"),
        10,
        300,
    )?;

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

    let mut tx = ctx.db.begin().await?;
    let bound = bind_session_in_tx(&ctx, &mut tx, &jar, &user_id, &role, None).await?;
    tx.commit().await?;

    let destination = if bound.organization_count == 1 {
        crate::routes::status::show_status()
    } else {
        crate::routes::organizations::list_organizations()
    };
    let jar = apply_bound_session(&ctx, jar, bound);
    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        destination,
        &Flash::success("Signed in."),
    ))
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
