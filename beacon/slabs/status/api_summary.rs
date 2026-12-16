use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use slabs::prelude::*;

use super::_helpers::{
    load_or_build_snapshot, statuspage_component_status, statuspage_page_and_status,
};
use crate::discovered_slabs::_layout::load_brand;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/v2/summary.json", handle)
        .name("status.api_summary")
        .summary(
            "Serve Statuspage v2 compatible JSON summary of components, incidents, and maintenance",
        )
        .public()
}

async fn handle(State(ctx): State<AppCtx>, headers: HeaderMap) -> SlabResult<Response> {
    let brand = load_brand(&ctx).await;
    let snapshot = load_or_build_snapshot(&ctx).await?;
    let base_url = ctx.public_base_url(Some(&headers));
    let (page, status) = statuspage_page_and_status(&brand, &snapshot, &base_url);

    let components: Vec<Value> = snapshot
        .monitors
        .iter()
        .enumerate()
        .map(|(idx, m)| {
            json!({
                "id": m.id,
                "name": m.name,
                "status": statuspage_component_status(&m.status, m.under_maintenance),
                "position": idx + 1,
                "updated_at": m.last_checked_at.as_deref().unwrap_or(&snapshot.generated_at),
            })
        })
        .collect();

    let incidents: Vec<Value> = snapshot
        .active_incidents
        .iter()
        .map(|inc| {
            let sp_status = match inc.status.as_str() {
                "resolved" => "resolved",
                "degraded" => "monitoring",
                _ => "investigating",
            };
            let impact = if inc.status == "degraded" {
                "minor"
            } else {
                "major"
            };
            json!({
                "id": inc.id,
                "name": inc.title,
                "status": sp_status,
                "impact": impact,
                "shortlink": ctx.public_url(Some(&headers), &crate::routes::incidents::show_incident(&inc.id)),
                "created_at": inc.created_at,
                "updated_at": inc.updated_at,
                "body": inc.body_md,
            })
        })
        .collect();

    let scheduled_maintenances: Vec<Value> = snapshot
        .active_maintenances
        .iter()
        .map(|m| {
            json!({
                "id": m.id,
                "name": m.title,
                "status": m.status,
                "impact": "maintenance",
                "scheduled_for": m.starts_at,
                "scheduled_until": m.ends_at,
                "body": m.body_md,
            })
        })
        .collect();

    let body = serde_json::to_string(&json!({
        "page": page,
        "status": status,
        "components": components,
        "incidents": incidents,
        "scheduled_maintenances": scheduled_maintenances,
    }))
    .unwrap_or_else(|_| "{}".to_string());

    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use slabs::prelude::id;

    #[tokio::test]
    async fn serves_statuspage_v2_summary_json() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let mon_id = id::new("mon");
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, position, status, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Core API', 'core-api', 'https://api.example.com', 10.0, 'up', 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let body: Value = app.get("/api/v2/summary.json").await.assert_ok().json();
        assert_eq!(body["status"]["indicator"], "none");
        assert_eq!(body["components"][0]["name"], "Core API");
        assert_eq!(body["components"][0]["status"], "operational");
    }
}
