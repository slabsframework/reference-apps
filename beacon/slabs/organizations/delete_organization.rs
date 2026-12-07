use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{
    apply_bound_session, bind_session_in_tx, clear_org_cookie, list_memberships,
    load_current_organization, settings_id_for_org, status_cache_key, webhook_scope_for_org,
    DEFAULT_ORGANIZATION_ID,
};

const SESSION_TTL_DAYS: i64 = 30;

pub fn slab() -> SlabDef {
    SlabDef::post("/organization/delete", handle)
        .name("organizations.delete")
        .summary(
            "Permanently delete the current organization without deleting user accounts and notify all members by email",
        )
}

#[derive(Debug, Deserialize)]
struct DeleteOrganizationForm {
    #[serde(default)]
    organization_id: String,
    #[serde(default)]
    csrf_token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<DeleteOrganizationForm>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can delete an organization.",
        ));
    }
    ctx.rate_limit
        .check(&format!("org_delete:{}", session.user_id), 10, 300)?;
    html::verify_csrf(&ctx.auth, &session.id, &input.csrf_token)?;

    if input.organization_id.trim() != org.id {
        return Err(SlabError::conflict(
            "Your active organization changed. Open the organization page and try again.",
        ));
    }

    let mut tx = ctx.db.begin().await?;

    let actor: Option<(String, String, String)> = sqlx::query_as(
        "SELECT m.role, u.name, u.email \
         FROM organization_members m \
         JOIN users u ON u.id = m.user_id \
         WHERE m.organization_id = ? AND m.user_id = ?",
    )
    .bind(&org.id)
    .bind(&session.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((actor_role, actor_name, actor_email)) = actor else {
        return Err(SlabError::forbidden(
            "Only an organization admin can delete an organization.",
        ));
    };
    if actor_role != "admin" {
        return Err(SlabError::forbidden(
            "Only an organization admin can delete an organization.",
        ));
    }

    // slabs:allow-unscoped: actor verified as admin of this organization in this transaction
    let members: Vec<(String,)> = sqlx::query_as(
        "SELECT u.email \
         FROM organization_members m \
         JOIN users u ON u.id = m.user_id \
         WHERE m.organization_id = ? \
         ORDER BY m.created_at ASC, u.email ASC",
    )
    .bind(&org.id)
    .fetch_all(&mut *tx)
    .await?;

    // slabs:allow-unscoped: actor verified as admin of this organization in this transaction
    sqlx::query("DELETE FROM monitors WHERE organization_id = ?")
        .bind(&org.id)
        .execute(&mut *tx)
        .await?;

    // slabs:allow-unscoped: actor verified as admin of this organization in this transaction
    sqlx::query("DELETE FROM status_incidents WHERE organization_id = ?")
        .bind(&org.id)
        .execute(&mut *tx)
        .await?;

    // slabs:allow-unscoped: actor verified as admin of this organization in this transaction
    sqlx::query("DELETE FROM subscribers WHERE organization_id = ?")
        .bind(&org.id)
        .execute(&mut *tx)
        .await?;

    if org.id != DEFAULT_ORGANIZATION_ID {
        // slabs:allow-unscoped: actor verified as admin of this organization in this transaction
        sqlx::query("DELETE FROM settings WHERE id = ?")
            .bind(settings_id_for_org(&org.id))
            .execute(&mut *tx)
            .await?;

        // slabs:allow-unscoped: actor verified as admin of this organization in this transaction
        sqlx::query("DELETE FROM slabs_webhooks WHERE scope_id = ?")
            .bind(webhook_scope_for_org(&org.id))
            .execute(&mut *tx)
            .await?;
    }

    // Deleting the organization cascades memberships and invitations, while leaving all user rows intact.
    // slabs:allow-unscoped: actor verified as admin of this organization in this transaction
    sqlx::query("DELETE FROM organizations WHERE id = ?")
        .bind(&org.id)
        .execute(&mut *tx)
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "organization.deleted",
            "organization",
            &org.id,
            &json!({
                "name": org.name,
                "deleted_by": session.user_id,
                "notified_member_count": members.len(),
            }),
        )
        .await?;

    let safe_org_name = org.name.replace(['\n', '\r'], " ");
    let safe_actor_name = actor_name.replace(['\n', '\r'], " ");
    let organizations_url = ctx.public_url(
        Some(&headers),
        crate::routes::organizations::list_organizations(),
    );
    for (member_email,) in &members {
        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "send_alert_email",
                json!({
                    "to": member_email,
                    "subject": format!("{safe_org_name} was deleted on Beacon Probes"),
                    "headline": format!("{safe_org_name} was deleted"),
                    "body": format!(
                        "{safe_actor_name} ({actor_email}) deleted {safe_org_name} on Beacon Probes.\nAll monitors, check history, and pending invitations for {safe_org_name} were permanently deleted.\nYour Beacon Probes account still exists."
                    ),
                    "cta_label": "Open organizations",
                    "cta_url": organizations_url,
                }),
            )
            .await?;
    }

    let remaining = list_memberships(&mut *tx, &session.user_id).await?;
    let (jar, destination) = match remaining.as_slice() {
        [] => {
            let (_session, session_cookie) = ctx
                .auth
                .rotate_session_in_tx(&mut tx, &jar, &session.user_id, "member", SESSION_TTL_DAYS)
                .await?;
            (
                jar.add(session_cookie).add(clear_org_cookie(&ctx)),
                crate::routes::organizations::list_organizations(),
            )
        }
        [only] => {
            let bound = bind_session_in_tx(
                &ctx,
                &mut tx,
                &jar,
                &session.user_id,
                "member",
                Some(&only.organization_id),
            )
            .await?;
            (
                apply_bound_session(&ctx, jar, bound),
                crate::routes::status::show_status(),
            )
        }
        _ => {
            let bound =
                bind_session_in_tx(&ctx, &mut tx, &jar, &session.user_id, "member", None).await?;
            (
                apply_bound_session(&ctx, jar, bound),
                crate::routes::organizations::list_organizations(),
            )
        }
    };

    tx.commit().await?;

    if let Err(err) = ctx.cache.delete(&status_cache_key(&org.id)).await {
        tracing::warn!(
            error = %err,
            organization_id = %org.id,
            "failed to invalidate status summary cache after organization deletion"
        );
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        destination,
        &Flash::success(format!("Organization {} deleted.", org.name)),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use slabs::prelude::*;

    async fn session_and_csrf(
        app: &slabs::test::TestApp,
        user_id: &str,
        role: &str,
    ) -> (String, String) {
        let (session, cookie) = app.ctx.auth.create_session(user_id, role, 7).await.unwrap();
        let cookie_hdr = format!("{}={}", cookie.name(), cookie.value());
        let csrf = html::csrf_token(&app.ctx.auth, &session.id);
        (cookie_hdr, csrf)
    }

    #[tokio::test]
    async fn enforces_auth_admin_role_csrf_and_matching_organization_id() {
        let app = crate::test_app().await;

        app.post_form("/organization/delete", "")
            .await
            .assert_unauthorized();

        let (member_cookie, member_csrf) = session_and_csrf(&app, "usr_member", "member").await;
        app.post_form_with_cookie(
            "/organization/delete",
            &member_cookie,
            &format!("organization_id=org_beacon&csrf_token={member_csrf}"),
        )
        .await
        .assert_forbidden();

        let (admin_cookie, admin_csrf) = session_and_csrf(&app, "usr_admin", "admin").await;

        // Missing or invalid CSRF rejected
        app.post_form_with_cookie(
            "/organization/delete",
            &admin_cookie,
            "organization_id=org_beacon&csrf_token=invalid",
        )
        .await
        .assert_forbidden();

        // Mismatched organization_id rejected with 409 Conflict
        app.post_form_with_cookie(
            "/organization/delete",
            &admin_cookie,
            &format!("organization_id=org_other&csrf_token={admin_csrf}"),
        )
        .await
        .assert_status(StatusCode::CONFLICT);

        let (orgs,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(orgs, 1);
        assert!(app.enqueued_jobs().await.is_empty());
    }

    #[tokio::test]
    async fn admin_deletes_organization_without_deleting_users_and_emails_all_members() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();

        // Give the admin a clear display name and add a monitor, check result, and pending invitation
        sqlx::query("UPDATE users SET name = 'Alice Admin' WHERE id = 'usr_admin'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        sqlx::query("UPDATE organizations SET name = 'Acme\r\nOps' WHERE id = 'org_beacon'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        let monitor_id = id::new("mon");
        sqlx::query(
            "INSERT INTO monitors \
             (id, name, slug, url, method, expected_status, interval_secs, position, status, \
              consecutive_failures, enabled, created_by, created_at, updated_at, organization_id) \
             VALUES (?, 'Acme API', 'acme-api', 'https://example.com', 'GET', 200, 60, 1.0, 'up', 0, 1, 'usr_admin', ?, ?, 'org_beacon')",
        )
        .bind(&monitor_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, checked_at) \
             VALUES (?, ?, 'up', 200, 35, ?)",
        )
        .bind(id::new("chk"))
        .bind(&monitor_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO organization_invitations (id, organization_id, email, invited_by, created_at) \
             VALUES (?, 'org_beacon', 'pending@example.com', 'usr_admin', ?)",
        )
        .bind(id::new("inv"))
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.ctx
            .cache
            .set("beacon:status_summary", "stale", 300)
            .await
            .unwrap();

        let (admin_cookie, csrf) = session_and_csrf(&app, "usr_admin", "admin").await;
        let res = app
            .post_form_with_cookie(
                "/organization/delete",
                &admin_cookie,
                &format!("organization_id=org_beacon&csrf_token={csrf}"),
            )
            .await;
        res.assert_redirect("/organizations");
        let rotated_cookie = res.session_cookie().expect("rotated session cookie");

        // Organization, memberships, monitors, check history, and invitations are deleted
        let (orgs,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(orgs, 0);

        let (memberships,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_members WHERE organization_id = 'org_beacon'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(memberships, 0);

        let (monitors,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE organization_id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(monitors, 0);

        let (checks,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM check_results WHERE monitor_id = ?")
                .bind(&monitor_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(checks, 0);

        let (invitations,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_invitations WHERE organization_id = 'org_beacon'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(invitations, 0);

        // No user accounts were deleted
        let (users,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(users, 3);

        // Status summary cache invalidated because a monitor was removed
        assert!(app
            .ctx
            .cache
            .get("beacon:status_summary")
            .await
            .unwrap()
            .is_none());

        // All 3 members receive an email naming the admin who deleted the organization
        assert_eq!(app.drain_jobs().await, 3);
        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 3);
        let mut recipients: Vec<String> = emails.iter().map(|e| e.to_addr.clone()).collect();
        recipients.sort();
        assert_eq!(
            recipients,
            vec![
                "usr_1@example.test".to_string(),
                "usr_admin@example.test".to_string(),
                "usr_member@example.test".to_string(),
            ]
        );
        for email in &emails {
            assert_eq!(email.subject, "Acme  Ops was deleted on Beacon Probes");
            assert!(email.text_body.contains(
                "Alice Admin (usr_admin@example.test) deleted Acme  Ops on Beacon Probes."
            ));
            assert!(email
                .text_body
                .contains("Your Beacon Probes account still exists."));
            assert!(email
                .text_body
                .contains("Open organizations: http://127.0.0.1:3000/organizations"));
        }

        // Admin's account still works and /organizations shows the empty state + create org option
        let after = app.get_with_cookie("/organizations", &rotated_cookie).await;
        after
            .assert_ok()
            .assert_contains("You do not belong to an organization yet.")
            .assert_contains("Create an organization");

        // Deleting an organization frees the creator to start a new one
        app.post_plain_form_with_cookie("/organizations", &rotated_cookie, "name=Rebuilt+Ops")
            .await
            .assert_redirect("/dashboard");

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "organization.deleted" && a.target_id == "org_beacon"));
    }

    #[tokio::test]
    async fn multi_org_admin_switches_to_remaining_organization_after_deleting_one() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();

        let second_org = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at, created_by) \
             VALUES (?, 'Second Team', 'second-team', ?, 'usr_admin')",
        )
        .bind(&second_org)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, 'usr_admin', 'member', ?)",
        )
        .bind(&second_org)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let (admin_cookie, csrf) = session_and_csrf(&app, "usr_admin", "admin").await;
        let res = app
            .post_form_with_cookie(
                "/organization/delete",
                &admin_cookie,
                &format!("organization_id=org_beacon&csrf_token={csrf}"),
            )
            .await;
        // One remaining organization -> redirects directly to /dashboard
        res.assert_redirect("/dashboard");
        let new_cookie = res.session_cookie().expect("rebound session cookie");

        let org_page = app.get_with_cookie("/organization", &new_cookie).await;
        org_page.assert_ok().assert_contains("Second Team");
        // Admin is a regular member in Second Team, so cannot delete Second Team
        app.get_with_cookie("/organization/delete", &new_cookie)
            .await
            .assert_forbidden();
    }
}
