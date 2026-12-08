use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{
    accept_invitation_in_tx, apply_bound_session, bind_session_in_tx, invitation_id_from_token,
    load_invitation,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/invitations/{token}", handle)
        .name("organizations.accept_invitation")
        .summary("Accept an organization invitation for an existing account")
        .public()
}

#[derive(Debug, Deserialize)]
struct AcceptInput {
    #[serde(default)]
    password: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    Path(token): Path<String>,
    SlabForm(input): SlabForm<AcceptInput>,
) -> SlabResult<Response> {
    ctx.rate_limit.check_in("org_accept_ip", &ip, 20, 300)?;

    let invitation_id = invitation_id_from_token(&ctx, &token)
        .map_err(|_| SlabError::bad_request("This invitation is invalid or expired."))?;
    let invitation = load_invitation(ctx.db.reader(), &invitation_id)
        .await?
        .ok_or_else(|| SlabError::bad_request("This invitation is invalid or expired."))?;

    ctx.rate_limit.check_in(
        "org_accept_pair",
        &format!("{ip}:{}", invitation.email),
        10,
        300,
    )?;

    let session = ctx.auth.optional_session(&jar).await?;
    let user_id = if let Some(session) = session.as_ref() {
        let email: Option<(String,)> = sqlx::query_as("SELECT email FROM users WHERE id = ?")
            .bind(&session.user_id)
            .fetch_optional(ctx.db.reader())
            .await?;
        let Some((email,)) = email else {
            return Err(SlabError::bad_request(
                "This invitation was sent to a different email address.",
            ));
        };
        if email != invitation.email {
            return Err(SlabError::bad_request(
                "This invitation was sent to a different email address.",
            ));
        }
        session.user_id.clone()
    } else {
        let account: Option<(String, String)> =
            sqlx::query_as("SELECT id, password_hash FROM users WHERE email = ?")
                .bind(&invitation.email)
                .fetch_optional(ctx.db.reader())
                .await?;
        let stored_hash = account.as_ref().map(|(_, hash)| hash.as_str());
        let verified = ctx
            .auth
            .verify_password_constant_time(&input.password, stored_hash)
            .await?;
        let Some((user_id, _)) = account.filter(|_| verified) else {
            return Err(SlabError::bad_request("Invalid email or password."));
        };
        user_id
    };

    let mut tx = ctx.db.begin().await?;
    let already: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM organization_members WHERE organization_id = ? AND user_id = ?",
    )
    .bind(&invitation.organization_id)
    .bind(&user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let now = ctx.clock.now_rfc3339();
    let org_id = accept_invitation_in_tx(&mut tx, &invitation.id, &user_id, &now).await?;
    sqlx::query("UPDATE users SET email_verified_at = COALESCE(email_verified_at, ?) WHERE id = ?")
        .bind(&now)
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
    if already.is_none() {
        ctx.audit
            .record_in_tx(
                &mut tx,
                Some(&user_id),
                "invitation.accepted",
                "organization_invitation",
                &invitation.id,
                &json!({ "organization_id": org_id }),
            )
            .await?;
    }
    let bound = bind_session_in_tx(&ctx, &mut tx, &jar, &user_id, "member", Some(&org_id)).await?;
    let jar = apply_bound_session(&ctx, jar, bound);
    tx.commit().await?;

    let message = if already.is_some() {
        format!("You already belong to {}.", invitation.organization_name)
    } else {
        format!("Joined {}.", invitation.organization_name)
    };
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::organizations::show_organization(),
        &Flash::success(message),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn existing_user_joins_a_second_organization() {
        let app = crate::test_app().await;
        app.post_form(
            "/signup",
            "name=Alice&email=alice@example.com&password=strong-password-1",
        )
        .await
        .assert_redirect("/dashboard");
        let carol = app
            .post_form(
                "/signup",
                "name=Carol&email=carol@example.com&password=strong-password-2",
            )
            .await;
        carol.assert_redirect("/dashboard");

        let (alice_id,): (String,) =
            sqlx::query_as("SELECT id FROM users WHERE email = 'alice@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        sqlx::query("UPDATE users SET email_verified_at = ? WHERE id = ?")
            .bind(app.ctx.clock.now_rfc3339())
            .bind(&alice_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        let alice_cookie = app.acting_as(&alice_id, "admin").await;
        app.post_form_with_cookie(
            "/organization/invitations",
            &alice_cookie,
            "email=carol@example.com",
        )
        .await
        .assert_redirect("/organization");

        let jobs = app.enqueued_jobs().await;
        let invite = jobs
            .iter()
            .find(|job| {
                job.job_name == "send_alert_email" && job.payload_json.contains("Join organization")
            })
            .expect("invite email");
        let payload: serde_json::Value = serde_json::from_str(&invite.payload_json).unwrap();
        let link = payload["cta_url"].as_str().expect("cta url");
        assert!(link.starts_with("http://127.0.0.1:3000/invitations/"));

        let page = app.get(link).await;
        page.assert_ok()
            .assert_contains("Join Alice's Organization")
            .assert_contains("Password");

        app.post_plain_form(link, "password=strong-password-2")
            .await
            .assert_redirect("/organization");

        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT o.name, m.role \
             FROM organization_members m \
             JOIN organizations o ON o.id = m.organization_id \
             JOIN users u ON u.id = m.user_id \
             WHERE u.email = 'carol@example.com' \
             ORDER BY m.created_at ASC",
        )
        .fetch_all(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(
            rows,
            vec![
                ("Carol's Organization".to_string(), "admin".to_string()),
                ("Alice's Organization".to_string(), "member".to_string()),
            ]
        );
    }

    #[tokio::test]
    async fn spent_invitation_cannot_be_replayed_after_member_leaves() {
        let app = crate::test_app().await;
        let alice = app
            .post_form(
                "/signup",
                "name=Alice+Owner&email=alice@example.com&password=strong-password-1",
            )
            .await;
        let alice_cookie = alice.session_cookie().expect("alice cookie");
        sqlx::query("UPDATE users SET email_verified_at = ? WHERE email = 'alice@example.com'")
            .bind(app.ctx.clock.now_rfc3339())
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        app.post_form(
            "/signup",
            "name=Carol+Member&email=carol@example.com&password=strong-password-2",
        )
        .await
        .assert_redirect("/dashboard");

        app.post_form_with_cookie(
            "/organization/invitations",
            &alice_cookie,
            "email=carol@example.com",
        )
        .await
        .assert_redirect("/organization");

        let (invitation_id,): (String,) = sqlx::query_as(
            "SELECT id FROM organization_invitations WHERE email = 'carol@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        let token =
            crate::discovered_slabs::_organizations::sign_invitation(&app.ctx, &invitation_id)
                .unwrap();
        let link = format!("/invitations/{token}");

        // Carol joins Alice's Organization via password sign-in on the invitation
        app.post_plain_form(&link, "password=strong-password-2")
            .await
            .assert_redirect("/organization");

        // Remove Carol from Alice's Organization without deleting the accepted invitation row
        sqlx::query(
            "DELETE FROM organization_members \
             WHERE user_id = (SELECT id FROM users WHERE email = 'carol@example.com') \
               AND organization_id = (SELECT organization_id FROM organization_invitations WHERE id = ?)",
        )
        .bind(&invitation_id)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Replaying the already-used invitation must fail and must not re-add membership
        app.post_plain_form(&link, "password=strong-password-2")
            .await
            .assert_status(axum::http::StatusCode::CONFLICT);

        let (rejoined,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_members \
             WHERE user_id = (SELECT id FROM users WHERE email = 'carol@example.com') \
               AND organization_id = (SELECT organization_id FROM organization_invitations WHERE id = ?)",
        )
        .bind(&invitation_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(rejoined, 0);
    }
}
