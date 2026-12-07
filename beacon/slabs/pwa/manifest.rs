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
        .summary("Serve the Progressive Web App manifest")
        .public()
}

async fn handle(State(ctx): State<AppCtx>) -> impl IntoResponse {
    let icon_url = ctx.assets.url("icon.svg");
    let png_icon_url = ctx.assets.url("icon-512.png");
    let body = json!({
        "id": "/",
        "name": "Beacon Probes",
        "short_name": "Beacon Probes",
        "description": "Open-source uptime monitor and public status page with 60-second HTTP checks and incident alerts.",
        "start_url": "/",
        "scope": "/",
        "display": "standalone",
        "background_color": "#0b1120",
        "theme_color": "#10b981",
        "categories": ["developer", "utilities"],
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
        let body = res.text();
        assert!(body.contains("\"name\":\"Beacon Probes\""));
        assert!(body.contains("\"short_name\":\"Beacon Probes\""));
        assert!(body.contains("\"display\":\"standalone\""));
        assert!(body.contains("\"background_color\":\"#0b1120\""));
        assert!(body.contains("\"theme_color\":\"#10b981\""));
        assert!(body.contains("\"id\":\"/\""));
        assert!(body.contains("\"scope\":\"/\""));
        assert!(body.contains("\"sizes\":\"512x512\""));
        assert!(body.contains("icon-512.png"));
    }
}
