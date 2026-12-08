use axum::{
    extract::State,
    http::{HeaderMap, Method, Uri},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{
    apply_bound_session, bind_session_in_tx, clear_org_cookie, list_memberships,
    load_current_organization,
};
use crate::discovered_slabs::_organizations::{
    cleanup_deleted_organization_assets, delete_organization_in_tx,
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
    uri: Uri,
    jar: CookieJar,
    SlabForm(input): SlabForm<DeleteOrganizationForm>,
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
            "Only an organization admin can delete an organization.",
        ));
    }
    if org.is_default() {
        return Err(SlabError::forbidden(
            "You cannot delete the default Beacon Probes organization.",
        ));
    }
    ctx.rate_limit
        .check_in("org_delete", &session.user_id, 3, 86_400)?;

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
         WHERE m.organization_id = ? AND u.email_verified_at IS NOT NULL \
         ORDER BY m.created_at ASC, u.email ASC",
    )
    .bind(&org.id)
    .fetch_all(&mut *tx)
    .await?;

    // Cascade-delete every domain and framework record associated with this organization,
    // while leaving all member user accounts intact.
    let cleanup = delete_organization_in_tx(&ctx, &mut tx, &org.id).await?;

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
                    "organization_id": org.id,
                    "to": member_email,
                    "subject": format!("{safe_org_name} was deleted on Beacon Probes"),
                    "headline": format!("{safe_org_name} was deleted"),
                    "body": format!(
                        "{safe_actor_name} ({actor_email}) deleted {safe_org_name} on Beacon Probes.\nAll monitors, check history, incidents, subscribers, webhooks, branding, and pending invitations for {safe_org_name} were permanently deleted.\nYour Beacon Probes account still exists."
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

    cleanup_deleted_organization_assets(&ctx, &cleanup).await;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        destination,
        &Flash::success(format!("Organization {} deleted.", org.name)),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use slabs::prelude::*;

    use super::super::_helpers::sign_org_cookie;

    async fn session_and_csrf(
        app: &slabs::test::TestApp,
        user_id: &str,
        role: &str,
    ) -> (String, String) {
        let (session, cookie) = app.ctx.auth.create_session(user_id, role, 7).await.unwrap();
        let cookie_hdr = format!("{}={}", cookie.name(), cookie.value());
        let csrf = html::action_token(
            &app.ctx.auth,
            &session.id,
            &axum::http::Method::POST,
            "/organization/delete",
        );
        (cookie_hdr, csrf)
    }

    async fn seed_custom_org(
        app: &slabs::test::TestApp,
        name: &str,
        slug: &str,
    ) -> (String, Vec<String>) {
        let now = app.ctx.clock.now_rfc3339();
        let org_id = id::new("org");
        let mut user_ids = Vec::new();
        for (display_name, email) in [
            ("Alice Admin", "alice@acme.test"),
            ("Bob Member", "bob@acme.test"),
            ("Carol Member", "carol@acme.test"),
        ] {
            let user_id = id::new("usr");
            sqlx::query(
                "INSERT INTO users (id, email, name, password_hash, role, email_verified_at, created_at) \
                 VALUES (?, ?, ?, 'hash', 'member', ?, ?)",
            )
            .bind(&user_id)
            .bind(email)
            .bind(display_name)
            .bind(&now)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
            user_ids.push(user_id);
        }

        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at, created_by) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&org_id)
        .bind(name)
        .bind(slug)
        .bind(&now)
        .bind(&user_ids[0])
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        for (idx, user_id) in user_ids.iter().enumerate() {
            let role = if idx == 0 { "admin" } else { "member" };
            sqlx::query(
                "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
                 VALUES (?, ?, ?, ?)",
            )
            .bind(&org_id)
            .bind(user_id)
            .bind(role)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        (org_id, user_ids)
    }

    #[tokio::test]
    async fn enforces_auth_admin_role_default_org_protection_csrf_and_matching_organization_id() {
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

        // Even an admin of the default Beacon Probes organization with valid CSRF cannot delete it.
        let (beacon_admin_cookie, beacon_admin_csrf) =
            session_and_csrf(&app, "usr_admin", "admin").await;
        app.post_form_with_cookie(
            "/organization/delete",
            &beacon_admin_cookie,
            &format!("organization_id=org_beacon&csrf_token={beacon_admin_csrf}"),
        )
        .await
        .assert_forbidden();

        let (org_id, user_ids) = seed_custom_org(&app, "Acme Ops", "acme-ops").await;
        let (admin_cookie, admin_csrf) = session_and_csrf(&app, &user_ids[0], "admin").await;

        // Missing or invalid CSRF rejected
        app.post_form_with_cookie(
            "/organization/delete",
            &admin_cookie,
            &format!("organization_id={org_id}&csrf_token=invalid"),
        )
        .await
        .assert_forbidden();

        // Mismatched organization_id (including org_beacon) rejected with 409 Conflict
        app.post_form_with_cookie(
            "/organization/delete",
            &admin_cookie,
            &format!("organization_id=org_beacon&csrf_token={admin_csrf}"),
        )
        .await
        .assert_status(StatusCode::CONFLICT);

        let (beacon_orgs,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(beacon_orgs, 1);
        let (custom_orgs,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = ?")
                .bind(&org_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(custom_orgs, 1);
        assert!(app.enqueued_jobs().await.is_empty());
    }

    #[tokio::test]
    async fn admin_deletes_organization_without_deleting_users_and_emails_all_members() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();

        let (org_id, user_ids) = seed_custom_org(&app, "Acme\r\nOps", "acme-ops").await;
        let admin_id = &user_ids[0];

        let monitor_id = id::new("mon");
        sqlx::query(
            "INSERT INTO monitors \
             (id, name, slug, url, method, expected_status, interval_secs, position, status, \
              consecutive_failures, enabled, created_by, created_at, updated_at, organization_id) \
             VALUES (?, 'Acme API', 'acme-api', 'https://example.com', 'GET', 200, 60, 1.0, 'up', 0, 1, ?, ?, ?, ?)",
        )
        .bind(&monitor_id)
        .bind(admin_id)
        .bind(&now)
        .bind(&now)
        .bind(&org_id)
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
             VALUES (?, ?, 'pending@example.com', ?, ?)",
        )
        .bind(id::new("inv"))
        .bind(&org_id)
        .bind(admin_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.ctx
            .scoped(&org_id)
            .cache
            .set(
                crate::discovered_slabs::_organizations::STATUS_SUMMARY_CACHE_KEY,
                "stale",
                300,
            )
            .await
            .unwrap();

        let (admin_cookie, csrf) = session_and_csrf(&app, admin_id, "admin").await;
        let res = app
            .post_form_with_cookie(
                "/organization/delete",
                &admin_cookie,
                &format!("organization_id={org_id}&csrf_token={csrf}"),
            )
            .await;
        res.assert_redirect("/organizations");
        let rotated_cookie = res.session_cookie().expect("rotated session cookie");

        // Organization, memberships, monitors, check history, and invitations are deleted
        let (orgs,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = ?")
            .bind(&org_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(orgs, 0);

        let (memberships,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organization_members WHERE organization_id = ?")
                .bind(&org_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(memberships, 0);

        let (monitors,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE organization_id = ?")
                .bind(&org_id)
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
            "SELECT COUNT(*) FROM organization_invitations WHERE organization_id = ?",
        )
        .bind(&org_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(invitations, 0);

        // No user accounts were deleted (3 seeded Beacon Probes users + 3 Acme users)
        let (users,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(users, 6);

        // Default organization remains intact
        let (default_orgs,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(default_orgs, 1);

        // Status summary cache invalidated
        assert!(app
            .ctx
            .scoped(&org_id)
            .cache
            .get(crate::discovered_slabs::_organizations::STATUS_SUMMARY_CACHE_KEY)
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
                "alice@acme.test".to_string(),
                "bob@acme.test".to_string(),
                "carol@acme.test".to_string(),
            ]
        );
        for email in &emails {
            assert_eq!(email.subject, "Acme  Ops was deleted on Beacon Probes");
            assert!(email
                .text_body
                .contains("Alice Admin (alice@acme.test) deleted Acme  Ops on Beacon Probes."));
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
            .any(|a| a.action == "organization.deleted" && a.target_id == org_id));
    }

    #[tokio::test]
    async fn multi_org_admin_switches_to_remaining_organization_after_deleting_one() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();

        let second_org = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at, created_by) \
             VALUES (?, 'Second Team', 'second-team', ?, 'usr_member')",
        )
        .bind(&second_org)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, 'usr_member', 'admin', ?)",
        )
        .bind(&second_org)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let (session_cookie, csrf) = session_and_csrf(&app, "usr_member", "admin").await;
        let org_cookie = sign_org_cookie(&app.ctx, &second_org).unwrap();
        let combined_cookie = format!(
            "{session_cookie}; {}={}",
            org_cookie.name(),
            org_cookie.value()
        );

        let res = app
            .post_form_with_cookie(
                "/organization/delete",
                &combined_cookie,
                &format!("organization_id={second_org}&csrf_token={csrf}"),
            )
            .await;
        // One remaining organization (Beacon Probes) -> redirects directly to /dashboard
        res.assert_redirect("/dashboard");
        let new_cookie = res.session_cookie().expect("rebound session cookie");

        let org_page = app.get_with_cookie("/organization", &new_cookie).await;
        org_page.assert_ok().assert_contains("Beacon Probes");
        // Remaining organization is Beacon Probes -> cannot delete
        app.get_with_cookie("/organization/delete", &new_cookie)
            .await
            .assert_forbidden();
    }

    #[tokio::test]
    async fn deleting_organization_cascades_all_associated_records_and_preserves_users() {
        use axum::body::Bytes;

        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x60, 0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x7a, 0x5e, 0xab, 0x3f,
            0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];

        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();

        // Create a dedicated organization with 2 members (admin + member) so we can verify
        // that org_beacon stays intact while every single record of this org is deleted.
        let org_id = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at, created_by) \
             VALUES (?, 'Cascade Corp', 'cascade-corp', ?, 'usr_admin')",
        )
        .bind(&org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, 'usr_admin', 'admin', ?), (?, 'usr_member', 'member', ?)",
        )
        .bind(&org_id)
        .bind(&now)
        .bind(&org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_invitations (id, organization_id, email, invited_by, created_at) \
             VALUES (?, ?, 'invitee@cascade.test', 'usr_admin', ?)",
        )
        .bind(id::new("inv"))
        .bind(&org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Branding settings + uploaded logo blob
        let logo = app
            .ctx
            .scoped(&org_id)
            .storage
            .put_resized_image("cascade.png", Bytes::from_static(PNG_1X1), 128, 128)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO settings (id, site_name, tagline, logo_blob_id, updated_at) \
             VALUES (?, 'Cascade Status', 'Cascade telemetry.', ?, ?)",
        )
        .bind(&org_id)
        .bind(&logo.id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Monitor + check result + heartbeat idempotency key
        let monitor_id = id::new("mon");
        sqlx::query(
            "INSERT INTO monitors \
                (id, organization_id, name, slug, url, method, expected_status, interval_secs, \
                 position, status, consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, ?, 'Cascade API', 'cascade-api', 'https://cascade.example.com/health', 'GET', 200, 60, \
                     1.0, 'up', 0, 1, 'usr_admin', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&org_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, checked_at) \
             VALUES (?, ?, 'up', 200, 18, ?)",
        )
        .bind(id::new("chk"))
        .bind(&monitor_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        let hb_scope = format!("heartbeat:{monitor_id}");
        let mut hb_tx = app.ctx.db.begin().await.unwrap();
        app.ctx
            .webhooks
            .claim_idempotency_in_tx(&mut hb_tx, &hb_scope, "deliv_cascade_1")
            .await
            .unwrap();
        hb_tx.commit().await.unwrap();

        // Incident (populates status_incidents + status_incidents_fts)
        let inc_id = id::new("inc");
        sqlx::query(
            "INSERT INTO status_incidents \
                (id, organization_id, monitor_id, title, slug, severity, status, body_md, \
                 fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, ?, ?, 'Cascade Unique Outage', 'cascade-unique-outage', 'major', \
                     'investigating', 'Cascade body text.', 'fp_cascade', 1, 'usr_admin', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&org_id)
        .bind(&monitor_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Subscriber
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at) \
             VALUES (?, ?, 'sub@cascade.test', 1, ?)",
        )
        .bind(id::new("sub"))
        .bind(&org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Webhook + delivery
        let hook = app
            .ctx
            .webhooks
            .register(
                &org_id,
                "Cascade Hook",
                "https://hooks.cascade.example.com/events",
                &["incident.created".to_string()],
            )
            .await
            .unwrap();
        let mut wh_tx = app.ctx.db.begin().await.unwrap();
        app.ctx
            .webhooks
            .dispatch_in_tx(
                &mut wh_tx,
                &org_id,
                "incident.created",
                &serde_json::json!({ "id": inc_id }),
            )
            .await
            .unwrap();
        wh_tx.commit().await.unwrap();

        // Personal access tokens: one bound to this organization, one to Beacon Probes
        let (cascade_token_id, cascade_token) =
            crate::org_token(&app, "usr_admin", &org_id, "Cascade token", "write").await;
        let (beacon_token_id, _) =
            crate::org_token(&app, "usr_admin", "org_beacon", "Beacon token", "read").await;

        // Cached status snapshot
        app.ctx
            .scoped(&org_id)
            .cache
            .set(
                crate::discovered_slabs::_organizations::STATUS_SUMMARY_CACHE_KEY,
                "cached-snapshot",
                300,
            )
            .await
            .unwrap();

        // Switch admin session to Cascade Corp and delete the organization
        let (session, session_cookie) = app
            .ctx
            .auth
            .create_session("usr_admin", "admin", 7)
            .await
            .unwrap();
        let org_cookie =
            crate::discovered_slabs::_organizations::sign_org_cookie(&app.ctx, &org_id).unwrap();
        let cookie_hdr = format!(
            "{}={}; {}={}",
            session_cookie.name(),
            session_cookie.value(),
            org_cookie.name(),
            org_cookie.value()
        );
        let csrf = html::action_token(
            &app.ctx.auth,
            &session.id,
            &axum::http::Method::POST,
            "/organization/delete",
        );

        app.post_form_with_cookie(
            "/organization/delete",
            &cookie_hdr,
            &format!("organization_id={org_id}&csrf_token={csrf}"),
        )
        .await
        .assert_redirect("/dashboard");

        // Every organization-scoped record is gone
        let checks: Vec<(&str, i64)> = vec![
            (
                "organizations",
                sqlx::query_scalar("SELECT COUNT(*) FROM organizations WHERE id = ?")
                    .bind(&org_id)
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap(),
            ),
            (
                "organization_members",
                sqlx::query_scalar(
                    "SELECT COUNT(*) FROM organization_members WHERE organization_id = ?",
                )
                .bind(&org_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap(),
            ),
            (
                "organization_invitations",
                sqlx::query_scalar(
                    "SELECT COUNT(*) FROM organization_invitations WHERE organization_id = ?",
                )
                .bind(&org_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap(),
            ),
            (
                "monitors",
                sqlx::query_scalar("SELECT COUNT(*) FROM monitors WHERE organization_id = ?")
                    .bind(&org_id)
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap(),
            ),
            (
                "check_results",
                sqlx::query_scalar("SELECT COUNT(*) FROM check_results WHERE monitor_id = ?")
                    .bind(&monitor_id)
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap(),
            ),
            (
                "status_incidents",
                sqlx::query_scalar(
                    "SELECT COUNT(*) FROM status_incidents WHERE organization_id = ?",
                )
                .bind(&org_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap(),
            ),
            (
                "status_incidents_fts",
                sqlx::query_scalar(
                    "SELECT COUNT(*) FROM status_incidents_fts WHERE incident_id = ?",
                )
                .bind(&inc_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap(),
            ),
            (
                "subscribers",
                sqlx::query_scalar("SELECT COUNT(*) FROM subscribers WHERE organization_id = ?")
                    .bind(&org_id)
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap(),
            ),
            (
                "settings",
                sqlx::query_scalar("SELECT COUNT(*) FROM settings WHERE id = ?")
                    .bind(&org_id)
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap(),
            ),
            (
                "slabs_blobs",
                sqlx::query_scalar("SELECT COUNT(*) FROM slabs_blobs WHERE id = ?")
                    .bind(&logo.id)
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap(),
            ),
            (
                "slabs_webhooks",
                sqlx::query_scalar("SELECT COUNT(*) FROM slabs_webhooks WHERE scope_id = ?")
                    .bind(&org_id)
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap(),
            ),
            (
                "slabs_webhook_deliveries",
                sqlx::query_scalar(
                    "SELECT COUNT(*) FROM slabs_webhook_deliveries WHERE webhook_id = ?",
                )
                .bind(&hook.id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap(),
            ),
            (
                "slabs_idempotency_keys",
                sqlx::query_scalar("SELECT COUNT(*) FROM slabs_idempotency_keys WHERE scope = ?")
                    .bind(&hb_scope)
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap(),
            ),
            (
                "slabs_access_tokens",
                sqlx::query_scalar("SELECT COUNT(*) FROM slabs_access_tokens WHERE id = ?")
                    .bind(&cascade_token_id)
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap(),
            ),
            (
                "slabs_access_tokens (scoped)",
                sqlx::query_scalar("SELECT COUNT(*) FROM slabs_access_tokens WHERE scope = ?")
                    .bind(&org_id)
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap(),
            ),
        ];
        for (table, count) in checks {
            assert_eq!(count, 0, "expected 0 remaining rows in {table}");
        }
        app.get_with_bearer("/monitors", &cascade_token)
            .await
            .assert_unauthorized();
        let (beacon_tokens,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_access_tokens WHERE id = ?")
                .bind(&beacon_token_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(beacon_tokens, 1, "tokens for other organizations survive");
        assert!(app.ctx.storage.get(&logo.id).await.is_err());
        assert!(app
            .ctx
            .scoped(&org_id)
            .cache
            .get(crate::discovered_slabs::_organizations::STATUS_SUMMARY_CACHE_KEY)
            .await
            .unwrap()
            .is_none());

        // Member user accounts and the default org_beacon remain completely intact
        let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(user_count, 3);
        let default_org_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM organizations WHERE id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(default_org_count, 1);
    }

    #[tokio::test]
    async fn an_action_token_for_another_route_cannot_delete_the_organization() {
        let app = crate::test_app().await;
        let (org_id, user_ids) = seed_custom_org(&app, "Acme Ops", "acme-ops").await;
        let (session, cookie) = app
            .ctx
            .auth
            .create_session(&user_ids[0], "admin", 7)
            .await
            .unwrap();
        let cookie_hdr = format!("{}={}", cookie.name(), cookie.value());
        let other = html::action_token(
            &app.ctx.auth,
            &session.id,
            &axum::http::Method::POST,
            "/logout",
        );

        app.post_form_with_cookie(
            "/organization/delete",
            &cookie_hdr,
            &format!("organization_id={org_id}&csrf_token={other}"),
        )
        .await
        .assert_forbidden();
        let (orgs,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = ?")
            .bind(&org_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(orgs, 1);
    }
}
