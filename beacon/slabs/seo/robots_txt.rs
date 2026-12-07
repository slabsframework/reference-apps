use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::IntoResponse,
};
use slabs::prelude::*;

use crate::discovered_slabs::_seo::{absolute_url, discovery_cache_control};

pub fn slab() -> SlabDef {
    SlabDef::get("/robots.txt", handle)
        .name("seo.robots_txt")
        .summary("Serve robots.txt crawler and AI search bot directives with sitemap reference")
        .public()
}

// Do not list pages that rely on a `noindex` meta tag, such as `/login`. A crawler that obeys
// robots.txt never fetches a blocked page, so it never reads the tag and can still list the
// bare URL in results.
const DISALLOWED_PATHS: &[&str] = &[
    "/monitors",
    "/organization",
    "/organizations",
    "/account",
    "/settings",
    "/docs",
    "/api/",
    "/auth/",
    "/invitations/",
    "/subscribe",
    "/unsubscribe",
    "/go/",
    "/stream/",
    "/ws/",
    "/support/",
    "/webhooks/",
    "/prefs",
    "/_slabs/",
];

const AI_CRAWLERS: &[&str] = &[
    "OAI-SearchBot",
    "ChatGPT-User",
    "GPTBot",
    "Claude-SearchBot",
    "Claude-User",
    "ClaudeBot",
    "PerplexityBot",
    "Perplexity-User",
    "Google-Extended",
    "Applebot",
    "Applebot-Extended",
];

fn write_disallow_block(out: &mut String, user_agent: &str) {
    out.push_str("User-agent: ");
    out.push_str(user_agent);
    out.push('\n');
    out.push_str("Allow: /\n");
    for path in DISALLOWED_PATHS {
        out.push_str("Disallow: ");
        out.push_str(path);
        out.push('\n');
    }
    out.push('\n');
}

async fn handle(State(ctx): State<AppCtx>, headers: HeaderMap) -> impl IntoResponse {
    let sitemap_url = absolute_url(&ctx, Some(&headers), crate::routes::seo::sitemap_xml());
    let llms_url = absolute_url(&ctx, Some(&headers), crate::routes::seo::llms_txt());

    let mut body = String::with_capacity(2048);
    body.push_str("# Beacon Probes crawler policy\n");
    body.push_str("# AI overview: ");
    body.push_str(&llms_url);
    body.push_str("\n\n");

    write_disallow_block(&mut body, "*");
    for bot in AI_CRAWLERS {
        write_disallow_block(&mut body, bot);
    }

    body.push_str("Sitemap: ");
    body.push_str(&sitemap_url);
    body.push('\n');

    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                discovery_cache_control(&ctx, &headers, "public, max-age=3600"),
            ),
        ],
        body,
    )
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    #[tokio::test]
    async fn serves_robots_txt_allowing_public_and_ai_search_crawlers() {
        let app =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;
        let res = app.get("/robots.txt").await;
        assert_eq!(res.status, StatusCode::OK);
        res.assert_header("content-type", "text/plain; charset=utf-8")
            .assert_header("cache-control", "public, max-age=3600");

        let body = res.text();
        assert!(body.contains("User-agent: *\nAllow: /"));
        assert!(body.contains("User-agent: OAI-SearchBot\nAllow: /"));
        assert!(body.contains("User-agent: Claude-SearchBot\nAllow: /"));
        assert!(body.contains("User-agent: PerplexityBot\nAllow: /"));
        assert!(!body.contains("Disallow: /login"));
        assert!(body.contains("Disallow: /monitors"));
        assert!(body.contains("Disallow: /invitations/"));
        assert!(body.contains("Disallow: /go/"));
        assert!(body.contains("Sitemap: https://beaconprobes.com/sitemap.xml"));
        assert!(body.contains("# AI overview: https://beaconprobes.com/llms.txt"));
    }
}
