use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::Response;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::load_current_organization;

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/subscribers/{subscriber_id}/remove", handle)
        .name("subscribers.remove_subscriber")
        .summary(
            "Unsubscribe someone who is not a member from the current organization's status alerts",
        )
}

#[derive(Debug, Deserialize)]
struct RemoveSubscriberForm {
    #[serde(default)]
    csrf_token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    uri: Uri,
    jar: CookieJar,
    Path(subscriber_id): Path<String>,
    SlabForm(input): SlabForm<RemoveSubscriberForm>,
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
            "Only an organization admin can unsubscribe people.",
        ));
    }
    ctx.rate_limit
        .check(&format!("subscriber_remove:{}", session.user_id), 60, 300)?;

    let mut tx = ctx.db.begin().await?;

    // slabs:allow-unscoped: current organization membership resolved before the query
    let target: Option<(String, bool)> = sqlx::query_as(
        "SELECT s.email,
                EXISTS (
                    SELECT 1 FROM organization_members m
                    JOIN users u ON u.id = m.user_id
                    WHERE m.organization_id = s.organization_id AND lower(u.email) = lower(s.email)
                )
         FROM subscribers s
         WHERE s.id = ? AND s.organization_id = ?",
    )
    .bind(&subscriber_id)
    .bind(&org.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((email, is_member)) = target else {
        return Err(SlabError::not_found(
            "Subscriber not found in this organization.",
        ));
    };
    if is_member {
        return Err(SlabError::forbidden(
            "Members turn their own alerts on or off from Account.",
        ));
    }

    sqlx::query("DELETE FROM subscribers WHERE id = ? AND organization_id = ?")
        .bind(&subscriber_id)
        .bind(&org.id)
        .execute(&mut *tx)
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "subscriber.removed",
            "subscriber",
            &subscriber_id,
            &json!({ "organization_id": org.id, "email": email }),
        )
        .await?;
    tx.commit().await?;

    Ok(htmx::flash_redirect_for(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::organizations::show_organization(),
        &Flash::success(format!("Unsubscribed {email} from status alerts.")),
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

    async fn actor(app: &TestApp, user_id: &str) -> Actor {
        let (session, cookie) = app
            .ctx
            .auth
            .create_session(user_id, "member", 7)
            .await
            .unwrap();
        Actor {
            cookie: format!("{}={}", cookie.name(), cookie.value()),
            session_id: session.id,
        }
    }

    /// Submit the unsubscribe form the way the subscribers table renders it.
    async fn post_remove(app: &TestApp, actor: &Actor, subscriber_id: &str) -> TestResponse {
        let path = format!("/settings/subscribers/{subscriber_id}/remove");
        let token = html::action_token(&app.ctx.auth, &actor.session_id, &Method::POST, &path);
        app.post_form_with_cookie(&path, &actor.cookie, &format!("csrf_token={token}"))
            .await
    }

    async fn organization(app: &TestApp) -> String {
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

    /// Adds a member and returns their user ID and email.
    async fn member(app: &TestApp, org_id: &str, role: &str) -> (String, String) {
        let user_id = id::new("usr");
        let email = format!("{user_id}@example.com");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, email_verified_at, created_at)
             VALUES (?, ?, 'Person', 'hash', 'member', ?, ?)",
        )
        .bind(&user_id)
        .bind(&email)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at)
             VALUES (?, ?, ?, ?)",
        )
        .bind(org_id)
        .bind(&user_id)
        .bind(role)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        (user_id, email)
    }

    async fn subscriber(app: &TestApp, org_id: &str, email: &str, confirmed: bool) -> String {
        let sub_id = id::new("sub");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, confirmed_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&sub_id)
        .bind(org_id)
        .bind(email)
        .bind(i64::from(confirmed))
        .bind(&now)
        .bind(confirmed.then_some(&now))
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sub_id
    }

    async fn subscriber_exists(app: &TestApp, sub_id: &str) -> bool {
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM subscribers WHERE id = ?")
            .bind(sub_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        count == 1
    }

    #[tokio::test]
    async fn admin_unsubscribes_confirmed_and_pending_outsiders() {
        let app = crate::test_app().await;
        let org_id = organization(&app).await;
        let (admin_id, _) = member(&app, &org_id, "admin").await;
        let admin = actor(&app, &admin_id).await;
        let confirmed = subscriber(&app, &org_id, "outsider@example.com", true).await;
        let pending = subscriber(&app, &org_id, "pending@example.com", false).await;

        let page = app.get_with_cookie("/organization", &admin.cookie).await;
        page.assert_ok()
            .assert_contains(&format!(
                "action=\"/settings/subscribers/{confirmed}/remove\""
            ))
            .assert_contains(&format!(
                "action=\"/settings/subscribers/{pending}/remove\""
            ))
            .assert_contains("Unsubscribe outsider@example.com");

        for sub_id in [&confirmed, &pending] {
            post_remove(&app, &admin, sub_id)
                .await
                .assert_redirect("/organization");
            assert!(!subscriber_exists(&app, sub_id).await);
        }

        let audits = app.audit_entries(10).await;
        for sub_id in [&confirmed, &pending] {
            assert!(audits
                .iter()
                .any(|a| a.action == "subscriber.removed" && &a.target_id == sub_id));
        }
    }

    #[tokio::test]
    async fn refuses_to_unsubscribe_members_of_the_organization() {
        let app = crate::test_app().await;
        let org_id = organization(&app).await;
        let (admin_id, _) = member(&app, &org_id, "admin").await;
        let admin = actor(&app, &admin_id).await;
        let (_, peer_email) = member(&app, &org_id, "member").await;
        // Subscribers and accounts can differ in letter case.
        let peer_sub = subscriber(&app, &org_id, &peer_email.to_uppercase(), true).await;

        let page = app.get_with_cookie("/organization", &admin.cookie).await;
        let html = page.assert_ok().text();
        let row_start = html
            .find(&format!("id=\"subscriber-row-{peer_sub}\""))
            .expect("member subscriber row");
        let row = &html[row_start..row_start + html[row_start..].find("</tr>").unwrap()];
        assert!(row.contains(">Member<"));
        assert!(!row.contains("/remove"));

        post_remove(&app, &admin, &peer_sub)
            .await
            .assert_forbidden();
        assert!(subscriber_exists(&app, &peer_sub).await);
    }

    #[tokio::test]
    async fn requires_a_signed_in_admin_token_and_the_same_organization() {
        let app = crate::test_app().await;
        let org_id = organization(&app).await;
        let (admin_id, _) = member(&app, &org_id, "admin").await;
        let admin = actor(&app, &admin_id).await;
        let (peer_id, _) = member(&app, &org_id, "member").await;
        let peer = actor(&app, &peer_id).await;
        let sub_id = subscriber(&app, &org_id, "outsider@example.com", true).await;
        let other_org = organization(&app).await;
        let other_sub = subscriber(&app, &other_org, "elsewhere@example.com", true).await;

        app.post_form(&format!("/settings/subscribers/{sub_id}/remove"), "")
            .await
            .assert_unauthorized();
        app.post_form_with_cookie(
            &format!("/settings/subscribers/{sub_id}/remove"),
            &admin.cookie,
            "csrf_token=forged",
        )
        .await
        .assert_forbidden();

        let peer_page = app.get_with_cookie("/organization", &peer.cookie).await;
        peer_page.assert_ok();
        assert!(!peer_page.text().contains("/remove\""));
        post_remove(&app, &peer, &sub_id).await.assert_forbidden();

        post_remove(&app, &admin, &other_sub)
            .await
            .assert_not_found();
        assert!(subscriber_exists(&app, &sub_id).await);
        assert!(subscriber_exists(&app, &other_sub).await);
    }
}
