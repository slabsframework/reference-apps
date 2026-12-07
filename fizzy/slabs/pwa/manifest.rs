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
        .summary("Serve the Fizzy Progressive Web App manifest")
        .public()
}

async fn handle(State(ctx): State<AppCtx>) -> impl IntoResponse {
    let icon_url = ctx.assets.url("icon.svg");
    let png_icon_url = ctx.assets.url("icon-512.png");
    let body = json!({
        "id": "/",
        "name": "Fizzy",
        "short_name": "Fizzy",
        "description": "A Kanban issue tracker with boards, cards, comments, and steps.",
        "start_url": "/",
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
        let res = app.get("/manifest.webmanifest").await;
        res.assert_ok();
        let manifest: serde_json::Value = serde_json::from_str(&res.text()).unwrap();
        assert_eq!(manifest["id"], "/");
        assert_eq!(manifest["scope"], "/");
        assert_eq!(manifest["display"], "standalone");
        assert!(manifest["description"]
            .as_str()
            .is_some_and(|d| !d.is_empty()));
        let icons = manifest["icons"].as_array().unwrap();
        assert!(icons
            .iter()
            .any(|i| i["type"] == "image/png" && i["sizes"] == "512x512"));
    }
}
