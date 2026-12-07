use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_action_tokens::verify_delete_token;
use crate::discovered_slabs::_organizations::{
    load_current_organization, STATUS_SUMMARY_CACHE_KEY,
};

pub fn slab() -> SlabDef {
    SlabDef::delete("/monitors/{monitor_id}", handle)
        .name("monitors.delete")
        .summary("Delete a monitor in the current organization")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    uri: Uri,
    Path(monitor_id): Path<String>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    if let Err(err) = verify_delete_token(&ctx, &session.id, uri.path(), &headers) {
        // Tokens expire after four hours; reload the list so the next click carries a fresh one.
        if htmx::is_htmx(&headers) {
            return Ok(htmx::flash_redirect_for(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::monitors::list_monitors(),
                &Flash::warning("This page had expired, so nothing was deleted. Try again."),
            ));
        }
        return Err(err);
    }
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can delete a monitor.",
        ));
    }
    ctx.rate_limit
        .check_in("monitor_delete", &org.id, 20, 300)?;

    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: current organization membership resolved before the query
    let res = sqlx::query("DELETE FROM monitors WHERE id = ? AND organization_id = ?")
        .bind(&monitor_id)
        .bind(&org.id)
        .execute(&mut *tx)
        .await?;
    if res.rows_affected() == 0 {
        return Err(SlabError::not_found("monitor not found"));
    }

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "monitor.deleted",
            "monitor",
            &monitor_id,
            &serde_json::json!({}),
        )
        .await?;

    tx.commit().await?;

    if let Err(err) = ctx
        .scoped(&org.id)
        .cache
        .delete(STATUS_SUMMARY_CACHE_KEY)
        .await
    {
        tracing::warn!(
            error = %err,
            monitor_id = %monitor_id,
            "failed to invalidate status summary cache"
        );
    }

    if htmx::is_htmx(&headers) {
        return Ok((
            StatusCode::OK,
            htmx::oob_delete(&format!("monitor-row-{monitor_id}")),
        )
            .into_response());
    }

    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovered_slabs::_action_tokens::ACTION_TOKEN_HEADER;
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };

    async fn seed_monitor(app: &slabs::test::TestApp, slug: &str) -> String {
        let id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, ?, ?, 'https://example.com', 'GET', 200, 60, 1.0, 'up', 0, 1, 'usr_1', ?, ?)",
        )
        .bind(&id)
        .bind(slug)
        .bind(slug)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        id
    }

    struct Actor {
        cookie: String,
        session_id: String,
    }

    async fn actor(app: &slabs::test::TestApp, user_id: &str, role: &str) -> Actor {
        let (session, cookie) = app.ctx.auth.create_session(user_id, role, 7).await.unwrap();
        Actor {
            cookie: format!("{}={}", cookie.name(), cookie.value()),
            session_id: session.id,
        }
    }

    /// Send `DELETE` the way the monitor list's Delete button does, with `token` in the header.
    async fn delete(
        app: &slabs::test::TestApp,
        actor: &Actor,
        path: &str,
        token: Option<&str>,
        htmx: bool,
    ) -> slabs::test::TestResponse {
        let mut req = Request::builder()
            .method(Method::DELETE)
            .uri(path)
            .header(header::COOKIE, &actor.cookie);
        if let Some(token) = token {
            req = req.header(ACTION_TOKEN_HEADER, token);
        }
        if htmx {
            req = req.header("hx-request", "true");
        }
        app.request(req.body(Body::empty()).unwrap()).await
    }

    fn token_for(app: &slabs::test::TestApp, actor: &Actor, path: &str) -> String {
        html::action_token(&app.ctx.auth, &actor.session_id, &Method::DELETE, path)
    }

    #[tokio::test]
    async fn only_organization_admin_can_delete_monitors() {
        let app = crate::test_app().await;
        let member = actor(&app, "usr_member", "member").await;
        let admin = actor(&app, "usr_admin", "admin").await;

        let m1 = seed_monitor(&app, "api-one").await;
        let m2 = seed_monitor(&app, "api-two").await;
        let p1 = format!("/monitors/{m1}");
        let p2 = format!("/monitors/{m2}");

        delete(
            &app,
            &member,
            &p1,
            Some(&token_for(&app, &member, &p1)),
            false,
        )
        .await
        .assert_forbidden();

        delete(&app, &admin, &p1, Some(&token_for(&app, &admin, &p1)), true)
            .await
            .assert_ok()
            .assert_contains("hx-swap-oob=\"delete\"")
            .assert_contains(&format!("monitor-row-{m1}"));

        delete(
            &app,
            &admin,
            &p2,
            Some(&token_for(&app, &admin, &p2)),
            false,
        )
        .await
        .assert_no_content();

        delete(
            &app,
            &admin,
            &p2,
            Some(&token_for(&app, &admin, &p2)),
            false,
        )
        .await
        .assert_not_found();

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "monitor.deleted" && a.target_id == m1));
        assert!(audits
            .iter()
            .any(|a| a.action == "monitor.deleted" && a.target_id == m2));
    }

    #[tokio::test]
    async fn rejects_missing_wrong_monitor_and_other_session_tokens() {
        let app = crate::test_app().await;
        let admin = actor(&app, "usr_admin", "admin").await;
        let other_admin = actor(&app, "usr_admin_two", "admin").await;
        let monitor = seed_monitor(&app, "api-one").await;
        let other = seed_monitor(&app, "api-two").await;
        let path = format!("/monitors/{monitor}");

        let for_other_monitor = token_for(&app, &admin, &format!("/monitors/{other}"));
        let for_other_session = token_for(&app, &other_admin, &path);
        let as_post = html::action_token(&app.ctx.auth, &admin.session_id, &Method::POST, &path);
        for token in [
            None,
            Some("invalid"),
            Some(for_other_monitor.as_str()),
            Some(for_other_session.as_str()),
            Some(as_post.as_str()),
        ] {
            delete(&app, &admin, &path, token, false)
                .await
                .assert_forbidden();
        }

        let remaining: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE id = ?")
            .bind(&monitor)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(
            remaining.0, 1,
            "a rejected token must not delete the monitor"
        );
    }

    #[tokio::test]
    async fn expired_page_sends_htmx_back_to_the_list_with_a_warning() {
        let app = crate::test_app().await;
        let admin = actor(&app, "usr_admin", "admin").await;
        let monitor = seed_monitor(&app, "api-one").await;

        delete(
            &app,
            &admin,
            &format!("/monitors/{monitor}"),
            Some("expired"),
            true,
        )
        .await
        .assert_ok()
        .assert_header("hx-redirect", crate::routes::monitors::list_monitors());
    }

    #[tokio::test]
    async fn list_renders_a_working_token_on_each_delete_button() {
        let app = crate::test_app().await;
        let admin = actor(&app, "usr_admin", "admin").await;
        let monitor = seed_monitor(&app, "api-one").await;

        let page = app
            .get_with_cookie(crate::routes::monitors::list_monitors(), &admin.cookie)
            .await;
        page.assert_ok();
        let body = page.text();
        let token = body
            .split("X-CSRF-Token&quot;:&quot;")
            .nth(1)
            .and_then(|rest| rest.split("&quot;").next())
            .expect("Delete button carries an hx-headers action token");

        delete(
            &app,
            &admin,
            &format!("/monitors/{monitor}"),
            Some(token),
            true,
        )
        .await
        .assert_ok()
        .assert_contains(&format!("monitor-row-{monitor}"));
    }
}
