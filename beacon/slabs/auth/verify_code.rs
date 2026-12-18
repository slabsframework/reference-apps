use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{rate_limited, LOGIN_EMAIL_COOKIE};

const LOGIN_PURPOSE: &str = "login";

pub fn slab() -> SlabDef {
    SlabDef::post("/auth/verify", handle)
        .name("auth.verify_code")
        .summary("Verify a 6-digit email sign-in code and start a session")
        .public()
}

#[derive(Debug, Deserialize)]
struct VerifyCodeInput {
    #[serde(default)]
    email: String,
    #[serde(default)]
    code: String,
}

fn default_name_from_email(email: &str) -> String {
    let local = email.split('@').next().unwrap_or("Teammate");
    let cleaned: String = local
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.len() >= 2 {
        trimmed.to_string()
    } else {
        "Teammate".to_string()
    }
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<VerifyCodeInput>,
) -> SlabResult<Response> {
    if let Err(err) = ctx.rate_limit.check_in("login_verify_ip", &ip, 20, 300) {
        return rate_limited(&ctx, &headers, jar, err, "sign-in attempts");
    }

    let email = ctx
        .auth
        .verify_cookie(&jar, LOGIN_EMAIL_COOKIE)
        .or_else(|| {
            let trimmed = input.email.trim().to_ascii_lowercase();
            (!trimmed.is_empty()).then_some(trimmed)
        });

    let Some(email) = email else {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            crate::routes::auth::show_login(),
            &Flash::error("Your sign-in session expired. Enter your email to get a new code."),
        ));
    };

    let code = input.code.trim();
    if code.is_empty() {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            crate::routes::auth::show_login(),
            &Flash::error("Enter the 6-digit code from your email."),
        ));
    }

    let valid = ctx
        .auth
        .consume_magic_link(&email, LOGIN_PURPOSE, code)
        .await?;
    if valid.is_none() {
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::auth::show_login(),
                &Flash::error("That code is invalid or expired. Try again or send a new code."),
            ));
        }
        return Err(SlabError::unauthorized("Invalid or expired sign-in code."));
    }

    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;

    let existing: Option<(String, String)> =
        sqlx::query_as("SELECT id, name FROM users WHERE email = ?")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;

    let (user_id, name) = if let Some((id, name)) = existing {
        (id, name)
    } else {
        let invite: Option<(String,)> = sqlx::query_as(
            "SELECT id FROM team_invitations WHERE email = ? AND accepted_at IS NULL",
        )
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((invite_id,)) = invite else {
            return Err(SlabError::unauthorized("Account not found."));
        };

        let new_user_id = id::new("usr");
        let name = default_name_from_email(&email);
        sqlx::query("INSERT INTO users (id, email, name, created_at) VALUES (?, ?, ?, ?)")
            .bind(&new_user_id)
            .bind(&email)
            .bind(&name)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE team_invitations SET accepted_at = ? WHERE id = ?")
            .bind(&now)
            .bind(&invite_id)
            .execute(&mut *tx)
            .await?;
        (new_user_id, name)
    };

    let (_session, session_cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user_id, "member", 30)
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&user_id),
            "auth.login_code",
            "user",
            &user_id,
            &json!({ "email": email }),
        )
        .await?;
    tx.commit().await?;

    let jar = jar
        .add(ctx.auth.clear_cookie(LOGIN_EMAIL_COOKIE))
        .add(session_cookie);

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_status(),
        &Flash::success(format!("Signed in as {name}.")),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn verifies_six_digit_code_and_accepts_pending_invitation() {
        let app = crate::test_app().await;

        let issued = app
            .ctx
            .auth
            .issue_magic_link("usr_1@example.test", "login", 15)
            .await
            .unwrap();
        let res = app
            .post_plain_form(
                "/auth/verify",
                &format!("email=usr_1@example.test&code={}", issued.code),
            )
            .await;
        res.assert_redirect("/");
        assert!(res.session_cookie().is_some());

        // Pending invitee joins automatically when verifying their code.
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO team_invitations (id, email, invited_by, created_at) VALUES ('inv_1', 'nora@example.test', 'usr_1', ?)",
        )
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let invite_code = app
            .ctx
            .auth
            .issue_magic_link("nora@example.test", "login", 15)
            .await
            .unwrap();
        let joined = app
            .post_plain_form(
                "/auth/verify",
                &format!("email=nora@example.test&code={}", invite_code.code),
            )
            .await;
        joined.assert_redirect("/");
        assert!(joined.session_cookie().is_some());

        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM users WHERE email = 'nora@example.test'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(count, 1);
    }
}
