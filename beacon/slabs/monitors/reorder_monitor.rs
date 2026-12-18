use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::post("/monitors/{monitor_id}/position", handle)
        .name("monitors.reorder")
        .summary("Move a monitor after another one, or to the top, in the shared monitor order")
}

#[derive(Debug, Deserialize)]
struct ReorderInput {
    /// The monitor this one now follows. Empty moves it to the top.
    #[serde(default)]
    after_id: String,
}

/// Gap between neighbors when positions are respaced.
const POSITION_STEP: f64 = 100.0;
/// Respace every monitor once two neighbors sit closer than this.
const MIN_GAP: f64 = 1e-6;

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(monitor_id): Path<String>,
    SlabForm(input): SlabForm<ReorderInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("monitor_reorder", &session.user_id, 120, 300)?;

    let after_id = input.after_id.trim();
    if after_id == monitor_id {
        return Err(SlabError::bad_request("A monitor cannot follow itself."));
    }

    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: single-tenant flat team where all teammates manage monitors
    let others: Vec<(String, f64)> = sqlx::query_as(
        "SELECT id, position FROM monitors WHERE id != ? ORDER BY position ASC, id ASC",
    )
    .bind(&monitor_id)
    .fetch_all(&mut *tx)
    .await?;
    let exists: Option<(String,)> = sqlx::query_as("SELECT name FROM monitors WHERE id = ?")
        .bind(&monitor_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((monitor_name,)) = exists else {
        return Err(SlabError::not_found("Monitor not found."));
    };

    // Index in `others` the moved monitor lands before.
    let insert_at = if after_id.is_empty() {
        0
    } else {
        others
            .iter()
            .position(|(id, _)| id == after_id)
            .map(|i| i + 1)
            .ok_or_else(|| SlabError::not_found("Monitor not found."))?
    };

    let prev = insert_at
        .checked_sub(1)
        .and_then(|i| others.get(i))
        .map(|(_, p)| *p);
    let next = others.get(insert_at).map(|(_, p)| *p);
    let fits = match (prev, next) {
        (Some(a), Some(b)) => b - a > MIN_GAP,
        _ => true,
    };

    let now = ctx.clock.now_rfc3339();
    if fits {
        let position = match (prev, next) {
            (Some(a), Some(b)) => (a + b) / 2.0,
            (Some(a), None) => a + POSITION_STEP,
            (None, Some(b)) => b - POSITION_STEP,
            (None, None) => POSITION_STEP,
        };
        sqlx::query("UPDATE monitors SET position = ?, updated_at = ? WHERE id = ?")
            .bind(position)
            .bind(&now)
            .bind(&monitor_id)
            .execute(&mut *tx)
            .await?;
    } else {
        // Neighbors ran out of room after many moves between them, so respace everyone.
        let mut ordered: Vec<&str> = others.iter().map(|(id, _)| id.as_str()).collect();
        ordered.insert(insert_at, monitor_id.as_str());
        for (i, id) in ordered.iter().enumerate() {
            sqlx::query("UPDATE monitors SET position = ? WHERE id = ?")
                .bind((i as f64 + 1.0) * POSITION_STEP)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
    }

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "monitor.moved",
            "monitor",
            &monitor_id,
            &serde_json::json!({
                "name": monitor_name,
                "after_id": (!after_id.is_empty()).then_some(after_id),
            }),
        )
        .await?;
    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    // The browser already shows the new order, so scripted requests need no body.
    if htmx::is_htmx(&headers) {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Ok(Redirect::to(crate::routes::monitors::list_monitors()).into_response())
}

#[cfg(test)]
mod tests {
    async fn seed(app: &slabs::test::TestApp, rows: &[(&str, f64)]) {
        let now = app.ctx.clock.now_rfc3339();
        for (id, position) in rows {
            sqlx::query(
                "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
                 position, status, enabled, created_by, created_at, updated_at) \
                 VALUES (?, ?, ?, 'https://example.com', 'GET', 0, 60, ?, 'up', 1, 'usr_1', ?, ?)",
            )
            .bind(id)
            .bind(id)
            .bind(id)
            .bind(position)
            .bind(&now)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }
    }

    async fn order(app: &slabs::test::TestApp) -> Vec<String> {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT id FROM monitors ORDER BY position ASC, id ASC")
                .fetch_all(app.ctx.db.reader())
                .await
                .unwrap();
        rows.into_iter().map(|(id,)| id).collect()
    }

    #[tokio::test]
    async fn moves_monitor_to_top_middle_and_bottom() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        seed(
            &app,
            &[("mon_a", 100.0), ("mon_b", 200.0), ("mon_c", 300.0)],
        )
        .await;

        app.post_plain_form_with_cookie("/monitors/mon_c/position", &cookie, "after_id=")
            .await
            .assert_redirect("/monitors");
        assert_eq!(order(&app).await, ["mon_c", "mon_a", "mon_b"]);

        app.post_plain_form_with_cookie("/monitors/mon_c/position", &cookie, "after_id=mon_a")
            .await
            .assert_redirect("/monitors");
        assert_eq!(order(&app).await, ["mon_a", "mon_c", "mon_b"]);

        app.post_plain_form_with_cookie("/monitors/mon_a/position", &cookie, "after_id=mon_b")
            .await
            .assert_redirect("/monitors");
        assert_eq!(order(&app).await, ["mon_c", "mon_b", "mon_a"]);
    }

    #[tokio::test]
    async fn status_page_follows_the_new_order() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        seed(&app, &[("mon_a", 100.0), ("mon_b", 200.0)]).await;

        let first = |body: String| body.find("mon_b").unwrap() > body.find("mon_a").unwrap();
        // Load the page once so the move has to clear the cached snapshot.
        assert!(first(app.get("/").await.text()));

        app.post_plain_form_with_cookie("/monitors/mon_b/position", &cookie, "after_id=")
            .await
            .assert_redirect("/monitors");
        assert!(!first(app.get("/").await.text()));
    }

    #[tokio::test]
    async fn respaces_positions_when_neighbors_run_out_of_room() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        seed(
            &app,
            &[("mon_a", 100.0), ("mon_b", 100.000_000_1), ("mon_c", 300.0)],
        )
        .await;

        app.post_plain_form_with_cookie("/monitors/mon_c/position", &cookie, "after_id=mon_a")
            .await
            .assert_redirect("/monitors");
        assert_eq!(order(&app).await, ["mon_a", "mon_c", "mon_b"]);

        let positions: Vec<(f64,)> =
            sqlx::query_as("SELECT position FROM monitors ORDER BY position ASC")
                .fetch_all(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(positions, [(100.0,), (200.0,), (300.0,)]);
    }

    #[tokio::test]
    async fn rejects_unknown_neighbor_and_leaves_order_alone() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        seed(&app, &[("mon_a", 100.0), ("mon_b", 200.0)]).await;

        app.post_plain_form_with_cookie("/monitors/mon_b/position", &cookie, "after_id=mon_zzz")
            .await
            .assert_not_found();
        assert_eq!(order(&app).await, ["mon_a", "mon_b"]);
    }
}
