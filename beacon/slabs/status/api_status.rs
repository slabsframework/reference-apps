use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{load_or_build_snapshot, statuspage_page_and_status};
use crate::discovered_slabs::_layout::load_brand;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/v2/status.json", handle)
        .name("status.api_status")
        .summary("Serve Statuspage v2 compatible overall status indicator JSON")
        .public()
}

async fn handle(State(ctx): State<AppCtx>, headers: HeaderMap) -> SlabResult<Response> {
    let brand = load_brand(&ctx).await;
    let snapshot = load_or_build_snapshot(&ctx).await?;
    let base_url = ctx.public_base_url(Some(&headers));
    let (page, status) = statuspage_page_and_status(&brand, &snapshot, &base_url);

    let body = serde_json::to_string(&json!({
        "page": page,
        "status": status,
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

    #[tokio::test]
    async fn serves_statuspage_v2_status_json() {
        let app = crate::test_app().await;
        let body: Value = app.get("/api/v2/status.json").await.assert_ok().json();
        assert_eq!(body["status"]["indicator"], "none");
        assert_eq!(body["status"]["description"], "All systems operational");
    }
}
