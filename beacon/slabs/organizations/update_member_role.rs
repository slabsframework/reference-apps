use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::Response;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{load_current_organization, role_label};

pub fn slab() -> SlabDef {
    SlabDef::post("/organization/members/{user_id}", handle)
        .name("organizations.update_role")
        .summary("Grant or remove admin access for someone in the current organization")
}

#[derive(Debug, Deserialize)]
struct RoleInput {
    #[serde(default)]
    role: String,
    #[serde(default)]
    csrf_token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    uri: Uri,
    jar: CookieJar,
    Path(user_id): Path<String>,
    SlabForm(input): SlabForm<RoleInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    html::verify_action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        uri.path(),
        &input.csrf_token,
    )?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can change roles.",
        ));
    }

    if user_id == session.user_id {
        return Err(SlabError::forbidden("You cannot change your own role."));
    }

    let role = input.role.trim().to_string();
    let mut v = Validate::new();
    v.one_of("role", &role, &["admin", "member"]);
    v.finish()?;

    ctx.rate_limit
        .check_in("org_role", &session.user_id, 30, 300)?;

    let mut tx = ctx.db.begin().await?;
    let actor: Option<(String,)> = sqlx::query_as(
        "SELECT role FROM organization_members WHERE organization_id = ? AND user_id = ?",
    )
    .bind(&org.id)
    .bind(&session.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if !actor.is_some_and(|(role,)| role == "admin") {
        return Err(SlabError::forbidden(
            "Only an organization admin can change roles.",
        ));
    }

    let existing: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT m.role, u.email, u.email_verified_at \
         FROM organization_members m JOIN users u ON u.id = m.user_id \
         WHERE m.organization_id = ? AND m.user_id = ?",
    )
    .bind(&org.id)
    .bind(&user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((previous_role, email, email_verified_at)) = existing else {
        return Err(SlabError::not_found("member not found"));
    };

    if role == "member" && previous_role == "admin" {
        let (other_admins,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_members \
             WHERE organization_id = ? AND role = 'admin' AND user_id != ?",
        )
        .bind(&org.id)
        .bind(&user_id)
        .fetch_one(&mut *tx)
        .await?;
        if other_admins == 0 {
            return Err(SlabError::conflict(
                "An organization needs at least one admin.",
            ));
        }
    }

    if previous_role != role {
        sqlx::query(
            "UPDATE organization_members SET role = ? WHERE organization_id = ? AND user_id = ?",
        )
        .bind(&role)
        .bind(&org.id)
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
        ctx.audit
            .record_in_tx(
                &mut tx,
                Some(&session.user_id),
                "member.role_changed",
                "organization_member",
                &user_id,
                &json!({
                    "organization_id": org.id,
                    "from": previous_role,
                    "to": role,
                }),
            )
            .await?;
        if email_verified_at.is_some()
            && ctx
                .rate_limit
                .check_in("org_role_email", &user_id, 3, 3_600)
                .is_ok()
        {
            let org_name = org.name.replace(['\n', '\r'], " ");
            let org_url = ctx.public_url(
                Some(&headers),
                crate::routes::organizations::show_organization(),
            );
            ctx.jobs
                .enqueue_in_tx(
                    &mut tx,
                    "send_alert_email",
                    json!({
                        "organization_id": org.id,
                        "to": email,
                        "subject": format!("Your role in {org_name} changed"),
                        "headline": "Your organization role changed",
                        "body": format!(
                            "An administrator changed your role in {org_name} from {} to {}.\nIf you did not expect this change, contact an administrator of {org_name}.",
                            role_label(&previous_role), role_label(&role),
                        ),
                        "cta_label": "View organization",
                        "cta_url": org_url,
                    }),
                )
                .await?;
        }
    }

    tx.commit().await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::organizations::show_organization(),
        &Flash::success("Role updated."),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use slabs::test::{TestApp, TestResponse};

    struct Actor {
        cookie: String,
        session_id: String,
    }

    async fn actor(app: &TestApp, user_id: &str, role: &str) -> Actor {
        let (session, cookie) = app.ctx.auth.create_session(user_id, role, 7).await.unwrap();
        Actor {
            cookie: format!("{}={}", cookie.name(), cookie.value()),
            session_id: session.id,
        }
    }

    /// Submit the role form the way the People list renders it, with an action token minted for
    /// `path`. `body` carries the other form fields.
    async fn post_role(app: &TestApp, actor: &Actor, path: &str, body: &str) -> TestResponse {
        let token = html::action_token(&app.ctx.auth, &actor.session_id, &Method::POST, path);
        app.post_form_with_cookie(path, &actor.cookie, &format!("{body}&csrf_token={token}"))
            .await
    }

    use axum::http::StatusCode;

    async fn seed_member(app: &slabs::test::TestApp, org_id: &str, role: &str) -> String {
        let user_id = id::new("usr");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, email_verified_at, created_at) \
             VALUES (?, ?, 'Operator', 'hash', 'member', ?, ?)",
        )
        .bind(&user_id)
        .bind(format!("{user_id}@example.com"))
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(org_id)
        .bind(&user_id)
        .bind(role)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        user_id
    }

    #[tokio::test]
    async fn admin_can_change_other_roles_but_not_their_own() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let org_id = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'Acme', ?, ?)",
        )
        .bind(&org_id)
        .bind(format!(
            "acme-{}",
            &org_id[org_id.len().saturating_sub(6)..]
        ))
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let alice = seed_member(&app, &org_id, "admin").await;
        let bob = seed_member(&app, &org_id, "member").await;
        let alice_cookie = actor(&app, &alice, "member").await;

        post_role(
            &app,
            &alice_cookie,
            &format!("/organization/members/{bob}"),
            "role=admin",
        )
        .await
        .assert_redirect("/organization");

        let (bob_role,): (String,) = sqlx::query_as(
            "SELECT role FROM organization_members WHERE organization_id = ? AND user_id = ?",
        )
        .bind(&org_id)
        .bind(&bob)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(bob_role, "admin");
        assert_eq!(app.drain_jobs().await, 1);
        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, format!("{bob}@example.com"));
        assert_eq!(emails[0].subject, "Your role in Acme changed");
        assert!(emails[0].text_body.contains("from Member to Admin"));
        assert!(emails[0]
            .text_body
            .contains("View organization: http://127.0.0.1:3000/organization"));
        assert!(emails[0]
            .html_body
            .as_deref()
            .unwrap()
            .contains("href=\"http://127.0.0.1:3000/organization\""));
        assert!(emails[0]
            .html_body
            .as_deref()
            .unwrap()
            .contains("from Member to Admin"));
        post_role(
            &app,
            &alice_cookie,
            &format!("/organization/members/{bob}"),
            "role=admin",
        )
        .await
        .assert_redirect("/organization");
        assert_eq!(app.drain_jobs().await, 0);

        for role in ["member", "admin"] {
            post_role(
                &app,
                &alice_cookie,
                &format!("/organization/members/{alice}"),
                &format!("role={role}"),
            )
            .await
            .assert_forbidden();
        }

        post_role(
            &app,
            &alice_cookie,
            &format!("/organization/members/{bob}"),
            "role=member",
        )
        .await
        .assert_redirect("/organization");
        let (bob_role,): (String,) = sqlx::query_as(
            "SELECT role FROM organization_members WHERE organization_id = ? AND user_id = ?",
        )
        .bind(&org_id)
        .bind(&bob)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(bob_role, "member");

        let bob_cookie = actor(&app, &bob, "admin").await;
        post_role(
            &app,
            &bob_cookie,
            &format!("/organization/members/{alice}"),
            "role=member",
        )
        .await
        .assert_forbidden();

        post_role(
            &app,
            &alice_cookie,
            &format!("/organization/members/{bob}"),
            "role=owner",
        )
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
        post_role(
            &app,
            &alice_cookie,
            "/organization/members/usr_admin",
            "role=member",
        )
        .await
        .assert_status(StatusCode::NOT_FOUND);
        app.post_form(&format!("/organization/members/{bob}"), "role=admin")
            .await
            .assert_unauthorized();
        assert_eq!(app.drain_jobs().await, 1);
        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 2);
        assert!(emails
            .iter()
            .all(|email| email.to_addr == format!("{bob}@example.com")));
        assert!(emails
            .iter()
            .any(|email| email.text_body.contains("from Admin to Member")));
    }

    #[tokio::test]
    async fn rejects_missing_wrong_person_and_plain_csrf_tokens() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let org_id = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'Acme', ?, ?)",
        )
        .bind(&org_id)
        .bind(&org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        let alice = seed_member(&app, &org_id, "admin").await;
        let bob = seed_member(&app, &org_id, "member").await;
        let carol = seed_member(&app, &org_id, "member").await;
        let alice = actor(&app, &alice, "member").await;
        let path = format!("/organization/members/{bob}");

        let for_carol = html::action_token(
            &app.ctx.auth,
            &alice.session_id,
            &Method::POST,
            &format!("/organization/members/{carol}"),
        );
        let for_removal = html::action_token(
            &app.ctx.auth,
            &alice.session_id,
            &Method::POST,
            &format!("{path}/remove"),
        );
        let wrong_route =
            html::action_token(&app.ctx.auth, &alice.session_id, &Method::POST, "/logout");
        for token in [
            String::new(),
            "invalid".to_string(),
            for_carol,
            for_removal,
            wrong_route,
        ] {
            app.post_form_with_cookie(
                &path,
                &alice.cookie,
                &format!("role=admin&csrf_token={token}"),
            )
            .await
            .assert_forbidden();
        }
        let (role,): (String,) = sqlx::query_as(
            "SELECT role FROM organization_members WHERE organization_id = ? AND user_id = ?",
        )
        .bind(&org_id)
        .bind(&bob)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(role, "member");
        assert!(app.enqueued_jobs().await.is_empty());
    }
}
