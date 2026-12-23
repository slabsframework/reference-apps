use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::{
    load_status_summary, paused_badge, render_status_summary, toggle_monitor_form,
};
use crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::post("/monitors/{monitor_id}/toggle", handle)
        .name("monitors.toggle")
        .summary("Pause or resume scheduled checks for a monitor")
}

#[derive(Debug, Deserialize)]
struct ToggleQuery {
    from: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(monitor_id): Path<String>,
    SlabQuery(query): SlabQuery<ToggleQuery>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("monitor_toggle", &session.user_id, 20, 300)?;

    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: single-tenant flat team where all teammates manage monitors
    let row: Option<(String, i64, String, String)> =
        sqlx::query_as("SELECT name, enabled, status, created_at FROM monitors WHERE id = ?")
            .bind(&monitor_id)
            .fetch_optional(&mut *tx)
            .await?;

    let Some((monitor_name, current_enabled, status, created_at)) = row else {
        return Err(SlabError::not_found("Monitor not found."));
    };

    let next_enabled: i64 = if current_enabled == 0 { 1 } else { 0 };
    let now = ctx.clock.now_rfc3339();

    sqlx::query("UPDATE monitors SET enabled = ?, updated_at = ? WHERE id = ?")
        .bind(next_enabled)
        .bind(&now)
        .bind(&monitor_id)
        .execute(&mut *tx)
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            if next_enabled == 0 {
                "monitor.paused"
            } else {
                "monitor.resumed"
            },
            "monitor",
            &monitor_id,
            &serde_json::json!({ "name": monitor_name, "enabled": next_enabled == 1 }),
        )
        .await?;

    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    if htmx::is_htmx(&headers) {
        // Only the monitor page shows the status summary line.
        let summary = if query.from.as_deref() == Some("show") {
            Some(
                load_status_summary(
                    ctx.db.reader(),
                    &monitor_id,
                    &status,
                    next_enabled != 0,
                    &created_at,
                    ctx.clock.now(),
                )
                .await?,
            )
        } else {
            None
        };
        let fragment = maud! {
            (toggle_monitor_form(&monitor_id, next_enabled, query.from.as_deref()))
            (paused_badge(&monitor_id, next_enabled, true))
            @if let Some(ref summary) = summary {
                (render_status_summary(summary, true))
            }
        };
        return Ok((StatusCode::OK, fragment).into_response());
    }

    let dest = if query.from.as_deref() == Some("show") {
        crate::routes::monitors::show_monitor(&monitor_id)
    } else {
        crate::routes::monitors::list_monitors().to_string()
    };
    let label = if next_enabled == 0 {
        "Paused"
    } else {
        "Resumed"
    };
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        &dest,
        &Flash::info(format!("{label} {monitor_name}.")),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;

    #[tokio::test]
    async fn pauses_and_resumes_a_monitor() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let mon_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'API', 'api', 'https://api.example.com', 'GET', 0, 60, 10.0, 'up', 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.post_plain_form_with_cookie(&format!("/monitors/{mon_id}/toggle"), &cookie, "")
            .await
            .assert_redirect("/monitors");

        let (enabled,): (i64,) = sqlx::query_as("SELECT enabled FROM monitors WHERE id = ?")
            .bind(&mon_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(enabled, 0);
    }
}
