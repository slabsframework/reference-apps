use axum::{
    extract::{Path, State},
    http::{HeaderMap, HeaderName, HeaderValue},
    response::Response,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::resolve_viewer_scope;

pub fn slab() -> SlabDef {
    SlabDef::get("/go/{slug}", handle)
        .name("status.visit_monitor")
        .summary("Safely redirect to an enabled monitor's external URL")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> SlabResult<Response> {
    let viewer = resolve_viewer_scope(&ctx, &jar, &headers).await?;
    let Some(org_id) = viewer.organization_id() else {
        return Err(SlabError::not_found("monitor not found"));
    };

    let row: Option<(String,)> = if viewer.is_authenticated() {
        sqlx::query_as("SELECT url FROM monitors WHERE slug = ? AND organization_id = ?")
            .bind(&slug)
            .bind(org_id)
            .fetch_optional(ctx.db.reader())
            .await?
    } else {
        sqlx::query_as(
            "SELECT url FROM monitors WHERE slug = ? AND organization_id = ? AND enabled = 1",
        )
        .bind(&slug)
        .bind(org_id)
        .fetch_optional(ctx.db.reader())
        .await?
    };

    let Some((url,)) = row else {
        return Err(SlabError::not_found("monitor not found"));
    };

    let mut response = redirect_external(&url)?;
    response.headers_mut().insert(
        HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex, nofollow"),
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use slabs::prelude::*;

    #[tokio::test]
    async fn redirects_valid_slug_and_rejects_unknown_or_unsafe_urls() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, position, status, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Edge API', 'edge-api', 'https://edge.example.com/status', 100.0, 'up', 1, 'usr_seed', ?, ?)",
        )
        .bind(id::new("mon"))
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let res = app.get("/go/edge-api").await;
        res.assert_status(StatusCode::SEE_OTHER);
        res.assert_header("x-robots-tag", "noindex, nofollow");
        assert_eq!(
            res.headers
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("https://edge.example.com/status")
        );

        app.get("/go/missing-service").await.assert_not_found();

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, position, status, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Bad URL', 'bad-url', 'javascript:alert(1)', 200.0, 'up', 1, 'usr_seed', ?, ?)",
        )
        .bind(id::new("mon"))
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.get("/go/bad-url")
            .await
            .assert_status(StatusCode::BAD_REQUEST);
    }
}
