use axum::{
    extract::State,
    http::{HeaderMap, Method, Uri},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{
    cleanup_deleted_organization_assets, clear_org_cookie, delete_organization_in_tx,
    is_default_organization, DeletedOrganizationCleanup,
};

use super::_helpers::{load_account_organizations, DeleteAccountImpact};

const REMOVED_REPORTER_LINE: &str = "Reporter: removed when the account was deleted";

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/account/delete", handle)
        .name("settings.delete_account")
        .summary(
            "Permanently delete the signed-in user account and any organizations where they are the only member",
        )
}

#[derive(Debug, Deserialize)]
struct DeleteAccountForm {
    #[serde(default)]
    csrf_token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    uri: Uri,
    jar: CookieJar,
    SlabForm(input): SlabForm<DeleteAccountForm>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    html::verify_action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        uri.path(),
        &input.csrf_token,
    )?;
    ctx.rate_limit
        .check(&format!("account_delete:{}", session.user_id), 10, 300)?;

    let mut tx = ctx.db.begin().await?;

    let user_row: Option<(String,)> = sqlx::query_as("SELECT email FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((email,)) = user_row else {
        return Err(SlabError::not_found("Account not found."));
    };

    let orgs = load_account_organizations(&mut *tx, &session.user_id).await?;
    let impact = DeleteAccountImpact::from_organizations(orgs.clone());

    let mut deleted_org_ids: Vec<String> = Vec::new();
    let mut deleted_cleanups: Vec<DeletedOrganizationCleanup> = Vec::new();

    for org in &orgs {
        if org.member_count <= 1 && !is_default_organization(&org.organization_id) {
            let cleanup = delete_organization_in_tx(&ctx, &mut tx, &org.organization_id).await?;
            deleted_cleanups.push(cleanup);

            ctx.audit
                .record_in_tx(
                    &mut tx,
                    Some(&session.user_id),
                    "organization.deleted",
                    "organization",
                    &org.organization_id,
                    &json!({
                        "name": org.name,
                        "reason": "sole_member_account_deleted",
                    }),
                )
                .await?;

            deleted_org_ids.push(org.organization_id.clone());
        } else {
            // Revoke invitations for this user's email in surviving organizations so old links cannot be replayed.
            // slabs:allow-unscoped: removing the signed-in user's own email invitations in their organizations
            sqlx::query(
                "DELETE FROM organization_invitations WHERE organization_id = ? AND email = ?",
            )
            .bind(&org.organization_id)
            .bind(&email)
            .execute(&mut *tx)
            .await?;
        }
    }

    sqlx::query(
        "UPDATE organizations SET created_by = NULL WHERE created_by = ? AND created_by IS NOT NULL",
    )
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;

    ctx.auth
        .revoke_all_for_user_in_tx(&mut tx, &session.user_id)
        .await?;

    ctx.auth.revoke_magic_links_in_tx(&mut tx, &email).await?;

    // Bug reports keep their description, page, and attachments for triage, but
    // lose the reporter's name and email. The first line of the detail written
    // by `support/report_bug.rs` names the reporter; a placeholder replaces it so
    // whoever triages the report knows why the reporter is missing.
    sqlx::query(
        "UPDATE slabs_incidents \
         SET detail = CASE WHEN instr(detail, char(10)) > 0 \
                           THEN ? || substr(detail, instr(detail, char(10))) \
                           ELSE ? END \
         WHERE kind = 'user_bug_report' \
           AND json_extract(context_json, '$.reporter_user_id') = ? \
           AND detail LIKE 'Reporter%'",
    )
    .bind(REMOVED_REPORTER_LINE)
    .bind(REMOVED_REPORTER_LINE)
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;

    // slabs:allow-unscoped: removing email subscriptions for the signed-in user's own email address
    sqlx::query("DELETE FROM subscribers WHERE email = ?")
        .bind(&email)
        .execute(&mut *tx)
        .await?;

    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(&session.user_id)
        .execute(&mut *tx)
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "account.deleted",
            "user",
            &session.user_id,
            &json!({ "deleted_organization_ids": deleted_org_ids }),
        )
        .await?;

    tx.commit().await?;

    for cleanup in &deleted_cleanups {
        cleanup_deleted_organization_assets(&ctx, cleanup).await;
    }

    let cleared = ctx.auth.clear_session_cookie();
    let jar = jar.add(cleared).add(clear_org_cookie(&ctx));

    let message = match impact.sole_member_orgs.as_slice() {
        [] => "Account deleted.".to_string(),
        [only] => format!("Account and organization {} deleted.", only.name),
        many => format!("Account and {} organizations deleted.", many.len()),
    };

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_home(),
        &Flash::info(message),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::*;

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
            "/settings/account/delete",
        );
        (cookie_hdr, csrf)
    }

    #[tokio::test]
    async fn requires_auth_and_valid_csrf_before_deleting_account() {
        let app = crate::test_app().await;

        app.post_form("/settings/account/delete", "")
            .await
            .assert_unauthorized();

        let (cookie_hdr, _csrf) = session_and_csrf(&app, "usr_member", "member").await;

        app.post_form_with_cookie("/settings/account/delete", &cookie_hdr, "")
            .await
            .assert_forbidden();

        app.post_form_with_cookie(
            "/settings/account/delete",
            &cookie_hdr,
            "csrf_token=invalid",
        )
        .await
        .assert_forbidden();

        let (still_exists,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM users WHERE id = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(still_exists, 1);
    }

    #[tokio::test]
    async fn deletes_user_sessions_and_tokens_while_keeping_shared_organization() {
        let app = crate::test_app().await;

        let (cookie_hdr, csrf) = session_and_csrf(&app, "usr_member", "member").await;
        let second_cookie = app.acting_as("usr_member", "member").await;
        let pat = app
            .ctx
            .auth
            .issue_access_token("usr_member", "member", "CI token", "write")
            .await
            .unwrap();
        app.ctx
            .auth
            .issue_magic_link("usr_member@example.test", "login", 15)
            .await
            .unwrap();

        let res = app
            .post_form_with_cookie(
                "/settings/account/delete",
                &cookie_hdr,
                &format!("csrf_token={csrf}"),
            )
            .await;
        res.assert_redirect("/");
        assert!(res.session_cookie().is_none());

        let (user_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM users WHERE id = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(user_count, 0);

        let (org_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(org_count, 1);

        let (remaining_members,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_members WHERE organization_id = 'org_beacon'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(remaining_members, 2);

        // All sessions, personal access tokens, and magic links for the user are revoked
        app.get_with_cookie("/account", &second_cookie)
            .await
            .assert_unauthorized();
        app.get_with_bearer("/monitors", &pat.token)
            .await
            .assert_unauthorized();
        let (magic_links,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM slabs_magic_links WHERE email = 'usr_member@example.test'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(magic_links, 0);

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "account.deleted" && a.target_id == "usr_member"));
        assert!(!audits.iter().any(|a| a.action == "organization.deleted"));
    }

    async fn file_bug_report(app: &slabs::test::TestApp, cookie_hdr: &str, text: &str) -> String {
        use axum::{
            body::Body,
            http::{header, Method, Request, StatusCode},
        };

        let boundary = "SLABSDELETEBUG";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\n{text}\r\n--{boundary}--\r\n"
        );
        let req = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(header::COOKIE, cookie_hdr)
            .header(header::ACCEPT, "application/json")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();
        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::CREATED);
        let payload: serde_json::Value = serde_json::from_slice(&res.bytes).unwrap();
        payload["id"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn removes_reporter_name_and_email_from_the_users_bug_reports() {
        let app = crate::test_app().await;
        let (member_cookie, csrf) = session_and_csrf(&app, "usr_member", "member").await;
        let (admin_cookie, _) = session_and_csrf(&app, "usr_admin", "admin").await;

        let member_report = file_bug_report(&app, &member_cookie, "Chart stays blank.").await;
        let admin_report = file_bug_report(&app, &admin_cookie, "Logo upload fails.").await;

        app.post_form_with_cookie(
            "/settings/account/delete",
            &member_cookie,
            &format!("csrf_token={csrf}"),
        )
        .await
        .assert_redirect("/");

        let scrubbed = app
            .ctx
            .incidents
            .get(&member_report)
            .await
            .unwrap()
            .unwrap();
        let detail = scrubbed.detail.as_deref().unwrap();
        assert!(detail.starts_with(&format!(
            "{}\nAccount role: member\n",
            super::REMOVED_REPORTER_LINE
        )));
        assert!(!detail.contains("usr_member@example.test"));
        assert!(detail.ends_with("\n\nChart stays blank."));
        let context: serde_json::Value = serde_json::from_str(&scrubbed.context_json).unwrap();
        assert_eq!(context["reporter_user_id"], "usr_member");

        let untouched = app.ctx.incidents.get(&admin_report).await.unwrap().unwrap();
        assert!(untouched
            .detail
            .as_deref()
            .unwrap()
            .contains("usr_admin@example.test"));
    }

    #[tokio::test]
    async fn sole_member_deletion_also_deletes_organization_monitors_and_invitations() {
        let app = crate::test_app().await;

        app.post_form(
            "/signup",
            "name=Solo+Team&email=solo@example.com&password=strong-password-1",
        )
        .await
        .assert_redirect("/dashboard");

        let (user_id, org_id): (String, String) = sqlx::query_as(
            "SELECT u.id, m.organization_id \
             FROM users u \
             JOIN organization_members m ON m.user_id = u.id \
             WHERE u.email = 'solo@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();

        let (cookie_hdr, csrf) = session_and_csrf(&app, &user_id, "admin").await;

        // Add a monitor, check result, and pending invitation to Solo Team
        let now = app.ctx.clock.now_rfc3339();
        let monitor_id = id::new("mon");
        sqlx::query(
            "INSERT INTO monitors \
             (id, name, slug, url, method, expected_status, interval_secs, position, status, \
              consecutive_failures, enabled, created_by, created_at, updated_at, organization_id) \
             VALUES (?, 'Solo API', 'solo-api', 'https://example.com', 'GET', 200, 60, 1.0, 'up', 0, 1, ?, ?, ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&user_id)
        .bind(&now)
        .bind(&now)
        .bind(&org_id)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, checked_at) \
             VALUES (?, ?, 'up', 200, 42, ?)",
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
        .bind(&user_id)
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

        let res = app
            .post_form_with_cookie(
                "/settings/account/delete",
                &cookie_hdr,
                &format!("csrf_token={csrf}"),
            )
            .await;
        res.assert_redirect("/");

        let (users,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users WHERE id = ?")
            .bind(&user_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(users, 0);

        let (orgs,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = ?")
            .bind(&org_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(orgs, 0);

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

        // Status summary cache for the deleted organization was invalidated
        assert!(app
            .ctx
            .scoped(&org_id)
            .cache
            .get(crate::discovered_slabs::_organizations::STATUS_SUMMARY_CACHE_KEY)
            .await
            .unwrap()
            .is_none());

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "organization.deleted" && a.target_id == org_id));
        assert!(audits
            .iter()
            .any(|a| a.action == "account.deleted" && a.target_id == user_id));
    }

    #[tokio::test]
    async fn multi_org_user_deletes_only_sole_member_organizations_and_preserves_shared_ones() {
        let app = crate::test_app().await;

        app.post_form(
            "/signup",
            "name=Multi+User&email=multi@example.com&password=strong-password-1",
        )
        .await
        .assert_redirect("/dashboard");

        let (user_id, solo_org_id): (String, String) = sqlx::query_as(
            "SELECT u.id, m.organization_id \
             FROM users u \
             JOIN organization_members m ON m.user_id = u.id \
             WHERE u.email = 'multi@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();

        // Also add user to shared org_beacon
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES ('org_beacon', ?, 'member', ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let (cookie_hdr, csrf) = session_and_csrf(&app, &user_id, "admin").await;
        app.post_form_with_cookie(
            "/settings/account/delete",
            &cookie_hdr,
            &format!("csrf_token={csrf}"),
        )
        .await
        .assert_redirect("/");

        let (solo_exists,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = ?")
                .bind(&solo_org_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(solo_exists, 0);

        let (shared_exists,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(shared_exists, 1);

        let (shared_members,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_members WHERE organization_id = 'org_beacon'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(shared_members, 3);
    }

    #[tokio::test]
    async fn sole_member_of_default_organization_deletes_account_without_deleting_default_org() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();

        // Leave usr_admin as the sole remaining member of org_beacon.
        sqlx::query(
            "DELETE FROM organization_members WHERE organization_id = 'org_beacon' AND user_id != 'usr_admin'",
        )
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let monitor_id = id::new("mon");
        sqlx::query(
            "INSERT INTO monitors \
             (id, name, slug, url, method, expected_status, interval_secs, position, status, \
              consecutive_failures, enabled, created_by, created_at, updated_at, organization_id) \
             VALUES (?, 'Default Probe', 'default-probe', 'https://example.com', 'GET', 200, 60, 1.0, 'up', 0, 1, 'usr_admin', ?, ?, 'org_beacon')",
        )
        .bind(&monitor_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, checked_at) \
             VALUES (?, ?, 'up', 200, 20, ?)",
        )
        .bind(id::new("chk"))
        .bind(&monitor_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, confirmed_at) \
             VALUES (?, 'org_beacon', 'public-sub@example.com', 1, ?, ?)",
        )
        .bind(id::new("sub"))
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.ctx
            .webhooks
            .register(
                "global",
                "Default Hook",
                "https://hooks.example.com/default",
                &["incident.created".to_string()],
            )
            .await
            .unwrap();

        let (cookie_hdr, csrf) = session_and_csrf(&app, "usr_admin", "admin").await;
        app.post_form_with_cookie(
            "/settings/account/delete",
            &cookie_hdr,
            &format!("csrf_token={csrf}"),
        )
        .await
        .assert_redirect("/");

        let (admin_exists,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM users WHERE id = 'usr_admin'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(admin_exists, 0);

        // Default organization and all of its data remain intact.
        let (default_org_exists,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(default_org_exists, 1);

        let (monitors,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE id = ?")
            .bind(&monitor_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(monitors, 1);

        let (checks,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM check_results WHERE monitor_id = ?")
                .bind(&monitor_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(checks, 1);

        let (subscribers,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM subscribers WHERE organization_id = 'org_beacon' AND email = 'public-sub@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(subscribers, 1);

        let (webhooks,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_webhooks WHERE scope_id = 'global'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(webhooks, 1);

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "account.deleted" && a.target_id == "usr_admin"));
        assert!(!audits
            .iter()
            .any(|a| a.action == "organization.deleted" && a.target_id == "org_beacon"));
    }

    #[tokio::test]
    async fn an_action_token_for_another_route_cannot_delete_the_account() {
        let app = crate::test_app().await;
        let (session, cookie) = app
            .ctx
            .auth
            .create_session("usr_member", "member", 7)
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
            "/settings/account/delete",
            &cookie_hdr,
            &format!("csrf_token={other}"),
        )
        .await
        .assert_forbidden();
        let (users,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users WHERE id = 'usr_member'")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(users, 1);
    }
}
