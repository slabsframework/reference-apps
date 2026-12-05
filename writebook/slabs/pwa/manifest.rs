use axum::{
    extract::State,
    http::{header, HeaderValue, StatusCode},
    response::IntoResponse,
};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/manifest.webmanifest", handle)
        .name("pwa.manifest")
        .summary("Serve the Writebook Progressive Web App manifest")
        .public()
}

async fn handle(State(ctx): State<AppCtx>) -> impl IntoResponse {
    let icon_url = ctx.assets.url("icon.svg");
    let body = json!({
        "name": "Writebook",
        "short_name": "Writebook",
        "start_url": crate::routes::web::show_bookshelf(),
        "display": "standalone",
        "background_color": "#ffffff",
        "theme_color": "#ffffff",
        "icons": [
            {
                "src": icon_url,
                "sizes": "any",
                "type": "image/svg+xml",
                "purpose": "any maskable"
            }
        ]
    })
    .to_string();

    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/manifest+json; charset=utf-8"),
        )],
        body,
    )
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn serves_pwa_manifest() {
        let app = crate::test_app().await;
        app.get("/manifest.webmanifest")
            .await
            .assert_ok()
            .assert_contains("\"display\":\"standalone\"");
    }
}
