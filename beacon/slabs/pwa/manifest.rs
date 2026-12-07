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
    let body = json!({
        "name": "Beacon Probes",
        "short_name": "Beacon Probes",
        "start_url": "/",
        "display": "standalone",
        "background_color": "#0b1120",
        "theme_color": "#10b981",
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
    }
}
