use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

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
    Path(monitor_id): Path<String>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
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

    #[tokio::test]
    async fn only_organization_admin_can_delete_monitors() {
        let app = crate::test_app().await;
        let member_cookie = app.acting_as("usr_member", "member").await;
        let admin_cookie = app.acting_as("usr_admin", "admin").await;

        let m1 = seed_monitor(&app, "api-one").await;
        let m2 = seed_monitor(&app, "api-two").await;

        app.delete_with_cookie(&format!("/monitors/{m1}"), &member_cookie)
            .await
            .assert_forbidden();

        let htmx_req = Request::builder()
            .method(Method::DELETE)
            .uri(format!("/monitors/{m1}"))
            .header(header::COOKIE, &admin_cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        app.request(htmx_req)
            .await
            .assert_ok()
            .assert_contains("hx-swap-oob=\"delete\"")
            .assert_contains(&format!("monitor-row-{m1}"));

        app.delete_with_cookie(&format!("/monitors/{m2}"), &admin_cookie)
            .await
            .assert_no_content();

        app.delete_with_cookie(&format!("/monitors/{m2}"), &admin_cookie)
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
}
