use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::Response;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::load_current_organization;

pub fn slab() -> SlabDef {
    SlabDef::post("/organization/members/{user_id}/remove", handle)
        .name("organizations.remove_member")
        .summary("Remove someone else from the current organization")
}

#[derive(Debug, Deserialize)]
struct RemoveMemberForm {
    #[serde(default)]
    csrf_token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    uri: Uri,
    jar: CookieJar,
    Path(user_id): Path<String>,
    SlabForm(input): SlabForm<RemoveMemberForm>,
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
            "Only an organization admin can remove people.",
        ));
    }
    if user_id == session.user_id {
        return Err(SlabError::forbidden("You cannot remove yourself."));
    }
    ctx.rate_limit
        .check(&format!("org_remove:{}", session.user_id), 30, 300)?;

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
            "Only an organization admin can remove people.",
        ));
    }

    let target: Option<(String, String)> = sqlx::query_as(
        "SELECT u.email, m.role FROM organization_members m \
         JOIN users u ON u.id = m.user_id \
         WHERE m.organization_id = ? AND m.user_id = ?",
    )
    .bind(&org.id)
    .bind(&user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((email, role)) = target else {
        return Err(SlabError::not_found(
            "Person not found in this organization.",
        ));
    };

    sqlx::query("DELETE FROM organization_members WHERE organization_id = ? AND user_id = ?")
        .bind(&org.id)
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
    // Revoke the removed person's personal access tokens for this organization.
    sqlx::query(
        "DELETE FROM slabs_access_tokens WHERE user_id = ? AND id IN \
         (SELECT token_id FROM organization_access_tokens WHERE organization_id = ?)",
    )
    .bind(&user_id)
    .bind(&org.id)
    .execute(&mut *tx)
    .await?;
    // Release the creator slot if the removed user created this organization so they are not blocked from starting a new one.
    sqlx::query("UPDATE organizations SET created_by = NULL WHERE id = ? AND created_by = ?")
        .bind(&org.id)
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
    // Accepted invitations can be replayed, so revoke the old link when removing access.
    sqlx::query("DELETE FROM organization_invitations WHERE organization_id = ? AND email = ?")
        .bind(&org.id)
        .bind(&email)
        .execute(&mut *tx)
        .await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "member.removed",
            "organization_member",
            &user_id,
            &json!({ "organization_id": org.id, "role": role }),
        )
        .await?;
    let org_name = org.name.replace(['\n', '\r'], " ");
    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "send_alert_email",
            json!({
                "to": email,
                "subject": format!("Removed from {org_name} on Beacon Probes"),
                "headline": format!("Removed from {org_name}"),
                "body": format!(
                    "An admin removed you from {org_name} on Beacon Probes.\nYour Beacon Probes account still exists.\nIf you did not expect this change, contact an admin of {org_name}."
                ),
            }),
        )
        .await?;
    tx.commit().await?;

    Ok(htmx::flash_redirect_for(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::organizations::show_organization(),
        &Flash::success("Person removed from the organization."),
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

    /// Submit the remove person form the way the People list renders it, with an action token
    /// minted for `path`.
    async fn post_remove(app: &TestApp, actor: &Actor, path: &str) -> TestResponse {
        let token = html::action_token(&app.ctx.auth, &actor.session_id, &Method::POST, path);
        app.post_form_with_cookie(path, &actor.cookie, &format!("csrf_token={token}"))
            .await
    }

    use axum::http::StatusCode;

    async fn organization(app: &slabs::test::TestApp) -> String {
        let org_id = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'Acme', ?, ?)",
        )
        .bind(&org_id)
        .bind(&org_id)
        .bind(app.ctx.clock.now_rfc3339())
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        org_id
    }

    async fn member(app: &slabs::test::TestApp, org_id: &str, role: &str) -> String {
        let user_id = id::new("usr");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query("INSERT INTO users (id, email, name, password_hash, role, email_verified_at, created_at) VALUES (?, ?, 'Person', 'hash', 'member', ?, ?)")
            .bind(&user_id)
            .bind(format!("{user_id}@example.com"))
            .bind(&now)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        sqlx::query("INSERT INTO organization_members (organization_id, user_id, role, created_at) VALUES (?, ?, ?, ?)")
            .bind(org_id)
            .bind(&user_id)
            .bind(role)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        user_id
    }

    async fn membership_count(app: &slabs::test::TestApp, org_id: &str, user_id: &str) -> i64 {
        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_members WHERE organization_id = ? AND user_id = ?",
        )
        .bind(org_id)
        .bind(user_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        count
    }

    #[tokio::test]
    async fn admin_removes_members_and_admins_without_deleting_their_accounts() {
        let app = crate::test_app().await;
        let org_id = organization(&app).await;
        let admin = member(&app, &org_id, "admin").await;
        let cookie = actor(&app, &admin, "member").await;
        for role in ["member", "admin"] {
            let target = member(&app, &org_id, role).await;
            let old_cookie = actor(&app, &target, "admin").await;
            post_remove(
                &app,
                &cookie,
                &format!("/organization/members/{target}/remove"),
            )
            .await
            .assert_redirect("/organization");
            assert_eq!(membership_count(&app, &org_id, &target).await, 0);
            let (accounts,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users WHERE id = ?")
                .bind(&target)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
            assert_eq!(accounts, 1);
            app.get_with_cookie("/organization", &old_cookie.cookie)
                .await
                .assert_forbidden();
            app.get_with_cookie("/monitors", &old_cookie.cookie)
                .await
                .assert_forbidden();
            post_remove(
                &app,
                &old_cookie,
                &format!("/organization/members/{admin}/remove"),
            )
            .await
            .assert_forbidden();
        }
        assert_eq!(membership_count(&app, &org_id, &admin).await, 1);
    }

    #[tokio::test]
    async fn removing_someone_revokes_only_their_tokens_for_this_organization() {
        let app = crate::test_app().await;
        let org_id = organization(&app).await;
        let admin = member(&app, &org_id, "admin").await;
        let target = member(&app, &org_id, "member").await;
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES ('org_beacon', ?, 'member', ?)",
        )
        .bind(&target)
        .bind(app.ctx.clock.now_rfc3339())
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        let (_, acme_token) = crate::org_token(&app, &target, &org_id, "Acme CI", "read").await;
        let (_, beacon_token) =
            crate::org_token(&app, &target, "org_beacon", "Beacon CI", "read").await;
        let (_, admin_token) = crate::org_token(&app, &admin, &org_id, "Admin CI", "read").await;
        app.get_with_bearer("/monitors", &acme_token)
            .await
            .assert_ok();

        let cookie = actor(&app, &admin, "member").await;
        post_remove(
            &app,
            &cookie,
            &format!("/organization/members/{target}/remove"),
        )
        .await
        .assert_redirect("/organization");

        app.get_with_bearer("/monitors", &acme_token)
            .await
            .assert_unauthorized();
        app.get_with_bearer("/monitors", &beacon_token)
            .await
            .assert_ok();
        app.get_with_bearer("/monitors", &admin_token)
            .await
            .assert_ok();
    }

    #[tokio::test]
    async fn refuses_self_removal_non_admins_and_people_in_other_organizations() {
        let app = crate::test_app().await;
        let org_id = organization(&app).await;
        let admin = member(&app, &org_id, "admin").await;
        let peer = member(&app, &org_id, "member").await;
        let admin_cookie = actor(&app, &admin, "member").await;
        let peer_cookie = actor(&app, &peer, "admin").await;
        let other_org = organization(&app).await;
        let outsider = member(&app, &other_org, "member").await;
        app.post_form(&format!("/organization/members/{peer}/remove"), "")
            .await
            .assert_unauthorized();
        post_remove(
            &app,
            &admin_cookie,
            &format!("/organization/members/{admin}/remove"),
        )
        .await
        .assert_forbidden();
        post_remove(
            &app,
            &peer_cookie,
            &format!("/organization/members/{admin}/remove"),
        )
        .await
        .assert_forbidden();
        post_remove(
            &app,
            &admin_cookie,
            &format!("/organization/members/{outsider}/remove"),
        )
        .await
        .assert_status(StatusCode::NOT_FOUND);
        assert_eq!(membership_count(&app, &org_id, &admin).await, 1);
        assert_eq!(membership_count(&app, &org_id, &peer).await, 1);
        assert_eq!(membership_count(&app, &other_org, &outsider).await, 1);
        assert!(app.enqueued_jobs().await.is_empty());
    }

    #[tokio::test]
    async fn revokes_old_invitation_and_preserves_other_organization_membership() {
        let app = crate::test_app().await;
        let org_id = organization(&app).await;
        let admin = member(&app, &org_id, "admin").await;
        let target = member(&app, &org_id, "member").await;
        let other_org = organization(&app).await;
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query("INSERT INTO organization_members (organization_id, user_id, role, created_at) VALUES (?, ?, 'admin', ?)")
            .bind(&other_org).bind(&target).bind(&now)
            .execute(app.ctx.db.writer()).await.unwrap();
        let invitation_id = id::new("inv");
        sqlx::query("INSERT INTO organization_invitations (id, organization_id, email, invited_by, created_at, accepted_at) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(&invitation_id).bind(&org_id).bind(format!("{target}@example.com"))
            .bind(&admin).bind(&now).bind(&now)
            .execute(app.ctx.db.writer()).await.unwrap();
        let token = super::super::_helpers::sign_invitation(&app.ctx, &invitation_id).unwrap();
        let admin_cookie = actor(&app, &admin, "member").await;
        let target_cookie = actor(&app, &target, "member").await;
        post_remove(
            &app,
            &admin_cookie,
            &format!("/organization/members/{target}/remove"),
        )
        .await
        .assert_redirect("/organization");
        app.post_form_with_cookie(&format!("/invitations/{token}"), &target_cookie.cookie, "")
            .await
            .assert_status(StatusCode::BAD_REQUEST);
        assert_eq!(membership_count(&app, &org_id, &target).await, 0);
        assert_eq!(membership_count(&app, &other_org, &target).await, 1);
        app.post_form_with_cookie(
            "/organization/invitations",
            &admin_cookie.cookie,
            &format!("email={target}@example.com"),
        )
        .await
        .assert_redirect("/organization");
    }

    #[tokio::test]
    async fn removal_notifies_the_person_once_and_sanitizes_the_subject() {
        let app = crate::test_app().await;
        let org_id = organization(&app).await;
        sqlx::query("UPDATE organizations SET name = ? WHERE id = ?")
            .bind("Acme\r\nOperations")
            .bind(&org_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        let admin = member(&app, &org_id, "admin").await;
        let target = member(&app, &org_id, "member").await;
        let cookie = actor(&app, &admin, "member").await;
        let path = format!("/organization/members/{target}/remove");
        post_remove(&app, &cookie, &path)
            .await
            .assert_redirect("/organization");
        post_remove(&app, &cookie, &path)
            .await
            .assert_status(StatusCode::NOT_FOUND);
        assert_eq!(app.drain_jobs().await, 1);
        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, format!("{target}@example.com"));
        assert_eq!(
            emails[0].subject,
            "Removed from Acme  Operations on Beacon Probes"
        );
        assert!(emails[0]
            .text_body
            .contains("An admin removed you from Acme  Operations on Beacon Probes."));
        assert!(emails[0]
            .text_body
            .contains("Your Beacon Probes account still exists."));
        assert!(emails[0]
            .text_body
            .contains("contact an admin of Acme  Operations."));
    }

    #[tokio::test]
    async fn rejects_missing_wrong_person_and_plain_csrf_tokens() {
        let app = crate::test_app().await;
        let org_id = organization(&app).await;
        let admin = member(&app, &org_id, "admin").await;
        let target = member(&app, &org_id, "member").await;
        let other = member(&app, &org_id, "member").await;
        let admin = actor(&app, &admin, "member").await;
        let path = format!("/organization/members/{target}/remove");

        let other_path = format!("/organization/members/{other}/remove");
        let for_other =
            html::action_token(&app.ctx.auth, &admin.session_id, &Method::POST, &other_path);
        let plain_csrf = html::csrf_token(&app.ctx.auth, &admin.session_id);
        for body in [
            String::new(),
            "csrf_token=invalid".to_string(),
            format!("csrf_token={for_other}"),
            format!("csrf_token={plain_csrf}"),
        ] {
            app.post_form_with_cookie(&path, &admin.cookie, &body)
                .await
                .assert_forbidden();
        }
        assert_eq!(membership_count(&app, &org_id, &target).await, 1);
        assert!(app.enqueued_jobs().await.is_empty());
    }

    #[tokio::test]
    async fn plain_form_removal_redirects_with_see_other_and_htmx_gets_hx_redirect() {
        let app = crate::test_app().await;
        let org_id = organization(&app).await;
        let admin = member(&app, &org_id, "admin").await;
        let admin = actor(&app, &admin, "member").await;
        let first = member(&app, &org_id, "member").await;
        let second = member(&app, &org_id, "member").await;

        let path = format!("/organization/members/{first}/remove");
        let token = html::action_token(&app.ctx.auth, &admin.session_id, &Method::POST, &path);
        let res = app
            .post_plain_form_with_cookie(&path, &admin.cookie, &format!("csrf_token={token}"))
            .await;
        res.assert_status(StatusCode::SEE_OTHER)
            .assert_redirect("/organization");

        let res = post_remove(
            &app,
            &admin,
            &format!("/organization/members/{second}/remove"),
        )
        .await;
        res.assert_status(StatusCode::OK)
            .assert_redirect("/organization");
        assert!(res.headers.get("location").is_none());
    }

    #[tokio::test]
    async fn the_people_list_renders_tokens_that_the_slab_accepts() {
        let app = crate::test_app().await;
        let org_id = organization(&app).await;
        let admin = member(&app, &org_id, "admin").await;
        let target = member(&app, &org_id, "member").await;
        let admin = actor(&app, &admin, "member").await;

        let html = app
            .get_with_cookie("/organization", &admin.cookie)
            .await
            .text();
        let path = format!("/organization/members/{target}/remove");
        let form = html
            .split("<form")
            .find(|form| form.contains(&format!("action=\"{path}\"")))
            .expect("remove form");
        let token = form
            .split("name=\"csrf_token\" value=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("action token");

        app.post_form_with_cookie(&path, &admin.cookie, &format!("csrf_token={token}"))
            .await
            .assert_redirect("/organization");
        assert_eq!(membership_count(&app, &org_id, &target).await, 0);
    }
}
