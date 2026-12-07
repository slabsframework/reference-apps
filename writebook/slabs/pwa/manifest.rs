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
    let png_icon_url = ctx.assets.url("icon-512.png");
    let body = json!({
        "id": "/",
        "name": "Writebook",
        "short_name": "Writebook",
        "description": "Write books in Markdown and publish them for readers.",
        "start_url": crate::routes::web::show_bookshelf(),
        "scope": "/",
        "display": "standalone",
        "background_color": "#ffffff",
        "theme_color": "#ffffff",
        "icons": [
            {
                "src": icon_url,
                "sizes": "any",
                "type": "image/svg+xml",
                "purpose": "any maskable"
            },
            {
                "src": png_icon_url,
                "sizes": "512x512",
                "type": "image/png",
                "purpose": "any"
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
            .assert_contains("\"display\":\"standalone\"")
            .assert_contains("\"id\":\"/\"")
            .assert_contains("\"scope\":\"/\"")
            .assert_contains("\"description\":")
            .assert_contains("\"image/png\"");
    }
}
