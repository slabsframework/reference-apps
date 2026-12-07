use axum::{extract::State, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{
    accept_invitation_in_tx, bind_session_in_tx, invitation_id_from_token, load_invitation,
    unique_org_slug,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/signup", handle)
        .name("auth.signup")
        .summary(
            "Register an operator account and start an organization, or join from an invitation",
        )
        .public()
}

#[derive(Debug, Deserialize)]
struct SignupInput {
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    invitation: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    SlabForm(input): SlabForm<SignupInput>,
) -> SlabResult<Response> {
    let name = input.name.trim().to_string();
    let email = input.email.trim().to_lowercase();

    let mut v = Validate::new();
    v.min_len("name", &name, 2);
    v.max_len("name", &name, 100);
    v.email("email", &email);
    v.min_len("password", &input.password, 8);
    v.max_len("password", &input.password, 128);
    v.finish()?;

    ctx.rate_limit.check_pair(
        &format!("signup:ip:{ip}"),
        20,
        &format!("signup:email:{email}"),
        5,
        300,
    )?;

    let invitation_token = input.invitation.trim().to_string();
    let invitation_id = if invitation_token.is_empty() {
        None
    } else {
        Some(
            invitation_id_from_token(&ctx, &invitation_token)
                .map_err(|_| SlabError::bad_request("This invitation is invalid or expired."))?,
        )
    };

    let password_hash = ctx.auth.hash_password(&input.password).await?;

    let mut tx = ctx.db.begin().await?;

    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?;
    if existing.is_some() {
        return Err(SlabError::conflict(
            "an account with that email address already exists",
        ));
    }

    let invitation = if let Some(invitation_id) = invitation_id.as_deref() {
        let invitation = load_invitation(&mut *tx, invitation_id)
            .await?
            .ok_or_else(|| SlabError::bad_request("This invitation is invalid or expired."))?;
        if invitation.accepted_at.is_some() {
            return Err(SlabError::conflict(
                "This invitation has already been used.",
            ));
        }
        if invitation.email != email {
            return Err(SlabError::bad_request(
                "This invitation is for a different email address.",
            ));
        }
        Some(invitation)
    } else {
        None
    };
    let role = if invitation.is_some() {
        "member"
    } else {
        "admin"
    };

    let user_id = id::new("usr");
    let created_at = ctx.clock.now_rfc3339();

    sqlx::query(
        "INSERT INTO users (id, email, name, password_hash, role, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&user_id)
    .bind(&email)
    .bind(&name)
    .bind(&password_hash)
    .bind(role)
    .bind(&created_at)
    .execute(&mut *tx)
    .await?;

    let subscriber_id = id::new("sub");
    sqlx::query(
        "INSERT INTO subscribers (id, email, confirmed, created_at, confirmed_at)
         VALUES (?, ?, 1, ?, ?)
         ON CONFLICT(email) DO UPDATE SET
             confirmed = 1,
             confirmed_at = COALESCE(confirmed_at, excluded.confirmed_at)",
    )
    .bind(&subscriber_id)
    .bind(&email)
    .bind(&created_at)
    .bind(&created_at)
    .execute(&mut *tx)
    .await?;

    let org_id = if let Some(invitation) = invitation.as_ref() {
        let org_id =
            accept_invitation_in_tx(&mut tx, &invitation.id, &user_id, &created_at).await?;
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
        org_id
    } else {
        let org_id = id::new("org");
        let slug = unique_org_slug(&mut *tx, &name, &org_id).await?;
        sqlx::query("INSERT INTO organizations (id, name, slug, created_at) VALUES (?, ?, ?, ?)")
            .bind(&org_id)
            .bind(&name)
            .bind(&slug)
            .bind(&created_at)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, ?, 'admin', ?)",
        )
        .bind(&org_id)
        .bind(&user_id)
        .bind(&created_at)
        .execute(&mut *tx)
        .await?;
        ctx.audit
            .record_in_tx(
                &mut tx,
                Some(&user_id),
                "organization.created",
                "organization",
                &org_id,
                &json!({ "name": name }),
            )
            .await?;
        org_id
    };

    let bound = bind_session_in_tx(&ctx, &mut tx, &jar, &user_id, role, Some(&org_id)).await?;

    let _audit_id = ctx
        .audit
        .record_in_tx(
            &mut tx,
            Some(&user_id),
            "user.signup",
            "user",
            &user_id,
            &json!({ "role": role, "organization_id": org_id }),
        )
        .await?;

    tx.commit().await?;

    let message = if invitation.is_some() {
        "You joined the organization. You are subscribed to incident alerts."
    } else {
        "Account created. You are subscribed to incident alerts."
    };
    let jar = jar.add(bound.session_cookie).add(bound.org_cookie);
    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        crate::routes::status::show_status(),
        &Flash::success(message),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn signup_starts_an_organization_for_each_account() {
        let app = crate::test_app().await;

        let first = app
            .post_form(
                "/signup",
                "name=Alice+Admin&email=alice@example.com&password=strong-password-1",
            )
            .await;
        first.assert_redirect("/dashboard");
        assert!(first.session_cookie().is_some());

        let (first_role,): (String,) =
            sqlx::query_as("SELECT role FROM users WHERE email = 'alice@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(first_role, "admin");

        let (alice_sub_confirmed,): (i64,) =
            sqlx::query_as("SELECT confirmed FROM subscribers WHERE email = 'alice@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(alice_sub_confirmed, 1);

        let second = app
            .post_form(
                "/signup",
                "name=Bob+Member&email=bob@example.com&password=strong-password-2",
            )
            .await;
        second.assert_redirect("/dashboard");
        assert!(second.session_cookie().is_some());

        let (second_role,): (String,) =
            sqlx::query_as("SELECT role FROM users WHERE email = 'bob@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(second_role, "admin");

        let memberships: Vec<(String, String)> = sqlx::query_as(
            "SELECT u.email, m.role \
             FROM organization_members m \
             JOIN users u ON u.id = m.user_id \
             WHERE u.email IN ('alice@example.com', 'bob@example.com') \
             ORDER BY u.email ASC",
        )
        .fetch_all(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(
            memberships,
            vec![
                ("alice@example.com".to_string(), "admin".to_string()),
                ("bob@example.com".to_string(), "admin".to_string()),
            ]
        );
        let (org_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organizations")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(org_count, 3);

        let duplicate = app
            .post_form(
                "/signup",
                "name=Alice+Again&email=alice@example.com&password=strong-password-3",
            )
            .await;
        duplicate.assert_status(StatusCode::CONFLICT);

        let entries = app.audit_entries(10).await;
        let signup_events: Vec<_> = entries
            .iter()
            .filter(|e| e.action == "user.signup")
            .collect();
        assert_eq!(signup_events.len(), 2);
    }

    #[tokio::test]
    async fn invitation_signup_joins_the_organization_instead_of_creating_one() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let invitation_id = id::new("inv");
        sqlx::query(
            "INSERT INTO organization_invitations \
                (id, organization_id, email, invited_by, created_at) \
             VALUES (?, 'org_beacon', 'invitee@example.com', 'usr_seed', ?)",
        )
        .bind(&invitation_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        let token =
            crate::discovered_slabs::_organizations::sign_invitation(&app.ctx, &invitation_id)
                .unwrap();

        let mismatched = app
            .post_form(
                "/signup",
                &format!(
                    "name=Wrong+Person&email=other@example.com&password=strong-password-1&invitation={token}"
                ),
            )
            .await;
        mismatched.assert_status(StatusCode::BAD_REQUEST);
        let (users,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM users WHERE email = 'other@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(users, 0);

        app.post_form(
            "/signup",
            &format!(
                "name=Invited+Person&email=invitee@example.com&password=strong-password-1&invitation={token}"
            ),
        )
        .await
        .assert_redirect("/dashboard");

        let (role, org_id): (String, String) = sqlx::query_as(
            "SELECT u.role, m.organization_id \
             FROM users u \
             JOIN organization_members m ON m.user_id = u.id \
             WHERE u.email = 'invitee@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(role, "member");
        assert_eq!(org_id, "org_beacon");
        let (org_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organizations")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(org_count, 1);
    }
}
