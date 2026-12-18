use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::monitor_name_form;
use crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::post("/monitors/{monitor_id}/name", handle)
        .name("monitors.rename")
        .summary("Rename a monitor without changing its public status page URL")
}

#[derive(Debug, Deserialize)]
struct RenameInput {
    #[serde(default)]
    name: String,
}

const NAME_ERROR: &str = "Enter a name. Keep it to 80 characters or fewer.";

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(monitor_id): Path<String>,
    SlabForm(input): SlabForm<RenameInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("monitor_rename", &session.user_id, 20, 300)?;

    let name = input.name.trim();
    let show_path = crate::routes::monitors::show_monitor(&monitor_id);
    let mut v = Validate::new();
    v.min_len("name", name, 1).max_len("name", name, 80);
    if v.finish().is_err() {
        if htmx::is_htmx(&headers) {
            let fragment = monitor_name_form(&monitor_id, name, Some(NAME_ERROR));
            return Ok((StatusCode::UNPROCESSABLE_ENTITY, fragment).into_response());
        }
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            &format!("{show_path}?rename=1"),
            &Flash::error(NAME_ERROR),
        ));
    }

    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: single-tenant flat team where all teammates manage monitors
    let previous: Option<(String,)> = sqlx::query_as("SELECT name FROM monitors WHERE id = ?")
        .bind(&monitor_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((previous_name,)) = previous else {
        return Err(SlabError::not_found("Monitor not found."));
    };

    if previous_name != name {
        sqlx::query("UPDATE monitors SET name = ?, updated_at = ? WHERE id = ?")
            .bind(name)
            .bind(ctx.clock.now_rfc3339())
            .bind(&monitor_id)
            .execute(&mut *tx)
            .await?;
        ctx.audit
            .record_in_tx(
                &mut tx,
                Some(&session.user_id),
                "monitor.renamed",
                "monitor",
                &monitor_id,
                &serde_json::json!({ "from": previous_name, "to": name }),
            )
            .await?;
    }
    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    // Reload the page so the breadcrumb, title, and heading all show the new name.
    let dest = show_path.to_string();
    if htmx::is_htmx(&headers) {
        return Ok((jar, htmx::redirect(&dest)).into_response());
    }
    Ok((jar, axum::response::Redirect::to(&dest)).into_response())
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;

    async fn seed_monitor(app: &slabs::test::TestApp) -> String {
        let mon_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Slabs Homepage', 'slabs-homepage', 'https://example.com', 'GET', 0, 60, 10.0, 'up', 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        mon_id
    }

    #[tokio::test]
    async fn renames_monitor_and_keeps_public_slug() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let mon_id = seed_monitor(&app).await;

        app.post_plain_form_with_cookie(
            &format!("/monitors/{mon_id}/name"),
            &cookie,
            "name=++Slabs+Docs++",
        )
        .await
        .assert_redirect(&format!("/monitors/{mon_id}"));

        let (name, slug): (String, String) =
            sqlx::query_as("SELECT name, slug FROM monitors WHERE id = ?")
                .bind(&mon_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(name, "Slabs Docs");
        assert_eq!(slug, "slabs-homepage");
    }

    #[tokio::test]
    async fn rejects_blank_name() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let mon_id = seed_monitor(&app).await;

        app.post_plain_form_with_cookie(&format!("/monitors/{mon_id}/name"), &cookie, "name=+++")
            .await
            .assert_redirect(&format!("/monitors/{mon_id}?rename=1"));

        let (name,): (String,) = sqlx::query_as("SELECT name FROM monitors WHERE id = ?")
            .bind(&mon_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(name, "Slabs Homepage");
    }
}
