use axum::{
    http::{header, HeaderValue, StatusCode},
    response::IntoResponse,
};
use slabs::prelude::*;

const FAVICON_ICO: &[u8] = include_bytes!("../../assets/favicon.ico");

pub fn slab() -> SlabDef {
    SlabDef::get("/favicon.ico", handle)
        .name("pwa.favicon")
        .summary("Serve the Beacon Probes favicon")
        .public()
}

async fn handle() -> impl IntoResponse {
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("image/x-icon"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            ),
        ],
        FAVICON_ICO,
    )
}

#[cfg(test)]
mod tests {
    use super::FAVICON_ICO;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn serves_favicon_ico_with_headers() {
        let app = crate::test_app().await;
        let res = app.get("/favicon.ico").await;
        assert_eq!(res.status, StatusCode::OK);
        res.assert_header("content-type", "image/x-icon")
            .assert_header("cache-control", "public, max-age=86400");
        assert!(res.bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]));
        assert_eq!(res.bytes.as_ref(), FAVICON_ICO);
    }

    #[tokio::test]
    async fn serves_hashed_svg_and_apple_touch_icon_assets() {
        let app = crate::test_app().await;

        let svg_url = app.ctx.assets.url("icon.svg");
        assert!(
            !svg_url.contains("/missing/"),
            "icon.svg should be loaded in ctx.assets"
        );
        app.get(&svg_url)
            .await
            .assert_ok()
            .assert_header("content-type", "image/svg+xml");

        let touch_url = app.ctx.assets.url("apple-touch-icon.png");
        assert!(
            !touch_url.contains("/missing/"),
            "apple-touch-icon.png should be loaded in ctx.assets"
        );
        app.get(&touch_url)
            .await
            .assert_ok()
            .assert_header("content-type", "image/png");
    }
}
