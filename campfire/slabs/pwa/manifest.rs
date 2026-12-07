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
        .summary("Serve the Campfire Progressive Web App manifest")
        .public()
}

async fn handle(State(ctx): State<AppCtx>) -> impl IntoResponse {
    let icon_url = ctx.assets.url("icon.svg");
    let png_icon_url = ctx.assets.url("icon-512.png");
    let body = json!({
        "id": "/",
        "name": "Campfire",
        "short_name": "Campfire",
        "description": "Real-time group chat for your team, built on Slabs.",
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
    use axum::http::StatusCode;

    #[tokio::test]
    async fn serves_pwa_manifest() {
        let app = crate::test_app().await;
        let res = app.get("/manifest.webmanifest").await;
        assert_eq!(res.status, StatusCode::OK);
        let manifest: serde_json::Value = serde_json::from_str(&res.text()).unwrap();
        assert_eq!(manifest["id"], "/");
        assert_eq!(manifest["scope"], "/");
        assert_eq!(manifest["display"], "standalone");
        assert_eq!(manifest["theme_color"], "#ffffff");
        assert_eq!(manifest["background_color"], "#ffffff");
        assert!(manifest["description"]
            .as_str()
            .is_some_and(|d| !d.is_empty()));
        let icons = manifest["icons"].as_array().unwrap();
        assert!(icons
            .iter()
            .any(|i| i["type"] == "image/png" && i["sizes"] == "512x512"));
    }
}
