use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use super::_helpers::{paused_badge, toggle_monitor_form};
use crate::discovered_slabs::_limits::{max_monitors_global, monitor_limit_message};
use crate::discovered_slabs::_organizations::{
    load_principal_organization, STATUS_SUMMARY_CACHE_KEY,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/monitors/{monitor_id}/toggle", handle)
        .name("monitors.toggle")
        .summary("Pause or resume scheduled checks for a monitor")
}

#[derive(Debug, Deserialize)]
struct ToggleQuery {
    from: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ToggleMonitorOutput {
    id: String,
    enabled: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(monitor_id): Path<String>,
    SlabQuery(query): SlabQuery<ToggleQuery>,
) -> SlabResult<Response> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let org = load_principal_organization(&ctx, &jar, &headers, &principal).await?;
    ctx.rate_limit
        .check_in("monitor_toggle", &org.id, 20, 300)?;

    let mut tx = ctx.db.begin().await?;

    // slabs:allow-unscoped: current organization membership resolved before the query
    let row: Option<(String, i64, Option<String>)> = sqlx::query_as(
        "SELECT name, enabled, last_checked_at FROM monitors WHERE id = ? AND organization_id = ?",
    )
    .bind(&monitor_id)
    .bind(&org.id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((monitor_name, current_enabled, last_checked_at)) = row else {
        return Err(SlabError::not_found("monitor not found"));
    };

    let next_enabled: i64 = if current_enabled == 0 { 1 } else { 0 };
    if next_enabled == 1 {
        let (global_enabled,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE enabled = 1")
                .fetch_one(&mut *tx)
                .await?;
        if global_enabled >= max_monitors_global() {
            return Err(SlabError::too_many_requests(300, monitor_limit_message()));
        }
    }

    let now_dt = ctx.clock.now();
    let now = ctx.clock.now_rfc3339();

    sqlx::query(
        "UPDATE monitors SET enabled = ?, updated_at = ? WHERE id = ? AND organization_id = ?",
    )
    .bind(next_enabled)
    .bind(&now)
    .bind(&monitor_id)
    .bind(&org.id)
    .execute(&mut *tx)
    .await?;

    let audit_action = if next_enabled == 0 {
        "monitor.paused"
    } else {
        "monitor.resumed"
    };

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&principal.user_id),
            audit_action,
            "monitor",
            &monitor_id,
            &serde_json::json!({
                "name": monitor_name,
                "enabled": next_enabled == 1,
            }),
        )
        .await?;

    let should_enqueue_check = next_enabled == 1
        && last_checked_at
            .as_deref()
            .and_then(|ts| {
                slabs::time::OffsetDateTime::parse(
                    ts,
                    &slabs::time::format_description::well_known::Rfc3339,
                )
                .ok()
            })
            .is_none_or(|dt| {
                (now_dt - dt.to_offset(slabs::time::UtcOffset::UTC)).whole_seconds() >= 60
            });

    if should_enqueue_check {
        ctx.jobs
            .enqueue_with_options_in_tx(
                &mut tx,
                "check_monitors",
                "checks",
                serde_json::json!({ "monitor_id": monitor_id }),
                3,
                0,
            )
            .await?;
    }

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

    if principal.auth_kind == "bearer" || wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(ToggleMonitorOutput {
                id: monitor_id,
                enabled: next_enabled == 1,
            }),
        )
            .into_response());
    }

    let from = query.from.as_deref();
    if htmx::is_htmx(&headers) {
        let fragment = maud! {
            (toggle_monitor_form(&monitor_id, next_enabled, from))
            (paused_badge(&monitor_id, next_enabled, true))
        };
        return Ok((StatusCode::OK, fragment).into_response());
    }

    let redirect_target = match from {
        Some("list") => crate::routes::monitors::list_monitors().to_string(),
        _ => crate::routes::monitors::show_monitor(&monitor_id),
    };
    let flash = if next_enabled == 0 {
        Flash::info("Monitor paused.")
    } else {
        Flash::success("Monitor resumed.")
    };

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        &redirect_target,
        &flash,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };

    async fn seed_monitor(app: &slabs::test::TestApp, slug: &str, enabled: i64) -> String {
        let id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Core API', ?, 'https://example.com/health', 'GET', 200, 60, \
             1.0, 'up', 0, ?, 'usr_1', ?, ?)",
        )
        .bind(&id)
        .bind(slug)
        .bind(enabled)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        id
    }

    #[tokio::test]
    async fn unauthenticated_and_read_only_bearer_are_rejected() {
        let app = crate::test_app().await;
        let mon_id = seed_monitor(&app, "auth-check", 1).await;

        let unauth = Request::builder()
            .method(Method::POST)
            .uri(format!("/monitors/{mon_id}/toggle"))
            .body(Body::empty())
            .unwrap();
        app.request(unauth).await.assert_unauthorized();

        let read_token = crate::org_bearer(&app, "usr_1", "org_beacon", "read").await;
        let read_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/monitors/{mon_id}/toggle"))
            .header(header::AUTHORIZATION, format!("Bearer {read_token}"))
            .body(Body::empty())
            .unwrap();
        app.request(read_req).await.assert_forbidden();

        let cookie = app.acting_as("usr_1", "member").await;
        app.post_empty_with_cookie("/monitors/mon_missing/toggle", &cookie)
            .await
            .assert_not_found();
    }

    #[tokio::test]
    async fn htmx_toggle_pauses_and_resumes_monitor_with_oob_badge_and_audit() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let mon_id = seed_monitor(&app, "toggle-htmx", 1).await;

        // Pause via HTMX
        let pause_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/monitors/{mon_id}/toggle?from=show"))
            .header(header::COOKIE, &cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let pause_resp = app.request(pause_req).await;
        pause_resp
            .assert_ok()
            .assert_contains("Resume")
            .assert_contains("aria-pressed=\"true\"")
            .assert_contains(&format!("id=\"monitor-paused-badge-{mon_id}\""))
            .assert_contains("hx-swap-oob=\"outerHTML\"")
            .assert_contains("Paused");

        let (enabled,): (i64,) = sqlx::query_as("SELECT enabled FROM monitors WHERE id = ?")
            .bind(&mon_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(enabled, 0);

        let jobs_after_pause = app.enqueued_jobs().await;
        assert!(jobs_after_pause.is_empty());

        // Resume via HTMX
        let resume_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/monitors/{mon_id}/toggle?from=show"))
            .header(header::COOKIE, &cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let resume_resp = app.request(resume_req).await;
        resume_resp
            .assert_ok()
            .assert_contains("Pause")
            .assert_contains("aria-pressed=\"false\"")
            .assert_contains(&format!("id=\"monitor-paused-badge-{mon_id}\""))
            .assert_contains("hx-swap-oob=\"outerHTML\"");
        assert!(!resume_resp.text().contains("Paused"));

        let (enabled_after,): (i64,) = sqlx::query_as("SELECT enabled FROM monitors WHERE id = ?")
            .bind(&mon_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(enabled_after, 1);

        let jobs_after_resume = app.enqueued_jobs().await;
        assert!(jobs_after_resume
            .iter()
            .any(|j| j.job_name == "check_monitors" && j.queue == "checks"));

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "monitor.paused" && a.target_id == mon_id));
        assert!(audits
            .iter()
            .any(|a| a.action == "monitor.resumed" && a.target_id == mon_id));
    }

    #[tokio::test]
    async fn bearer_write_and_plain_form_toggle_work_and_invalidate_status_cache() {
        let app = crate::test_app().await;
        let mon_id = seed_monitor(&app, "toggle-api", 1).await;

        // Warm status dashboard cache and confirm monitor is visible on `/dashboard`
        app.get("/dashboard")
            .await
            .assert_ok()
            .assert_contains("Core API");

        // Pause via Bearer write token -> JSON response
        let write_token = crate::org_bearer(&app, "usr_1", "org_beacon", "write").await;
        let api_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/monitors/{mon_id}/toggle"))
            .header(header::AUTHORIZATION, format!("Bearer {write_token}"))
            .body(Body::empty())
            .unwrap();
        let api_resp = app.request(api_req).await;
        api_resp.assert_ok();
        let body: ToggleMonitorOutput = api_resp.json();
        assert_eq!(body.id, mon_id);
        assert!(!body.enabled);

        // Cache was invalidated so paused monitor is no longer on public status dashboard
        let status_after_pause = app.get("/dashboard").await;
        status_after_pause.assert_ok();
        assert!(!status_after_pause.text().contains("Core API"));

        // Resume via non-HTMX form POST from list -> redirects back to /monitors
        let cookie = app.acting_as("usr_1", "member").await;
        app.post_empty_with_cookie(&format!("/monitors/{mon_id}/toggle?from=list"), &cookie)
            .await
            .assert_redirect("/monitors");

        // Visible again on public status dashboard
        app.get("/dashboard")
            .await
            .assert_ok()
            .assert_contains("Core API");
    }
}
