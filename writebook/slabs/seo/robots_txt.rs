use std::time::Duration;

use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/robots.txt", handle)
        .name("seo.robots_txt")
        .summary("Serve robots.txt: crawl the published library, skip the JSON API, and point to the sitemap")
        .public()
}

async fn handle(State(ctx): State<AppCtx>, headers: HeaderMap) -> SlabResult<Response> {
    // Draft and member-only pages carry a noindex tag instead of a Disallow rule: a crawler that
    // obeys robots.txt never fetches a blocked page, so it would never read the tag.
    let sitemap_url = ctx.public_url(Some(&headers), "/sitemap.xml");
    let body = format!("User-agent: *\nAllow: /\nDisallow: /api/\n\nSitemap: {sitemap_url}\n");
    Ok((
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                ctx.cache_control_for_public_urls(Duration::from_secs(3600)),
            ),
        ],
        body,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::header;

    #[tokio::test]
    async fn serves_robots_txt_with_sitemap_line() {
        let app = crate::test_app().await;
        let res = app.get("/robots.txt").await;
        res.assert_ok()
            .assert_contains("User-agent: *")
            .assert_contains("Allow: /")
            .assert_contains("Disallow: /api/")
            .assert_contains("/sitemap.xml");
        let content_type = res.headers.get(header::CONTENT_TYPE).unwrap();
        assert!(content_type.to_str().unwrap().starts_with("text/plain"));
    }
}
