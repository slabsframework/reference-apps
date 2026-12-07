use axum::{extract::State, http::HeaderMap, response::IntoResponse};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{resolve_viewer_scope, STATUS_REALTIME_TOPIC};

pub fn slab() -> SlabDef {
    SlabDef::get("/stream/status", handle)
        .name("realtime.status_sse")
        .summary("Stream live organization status updates over Server-Sent Events")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
) -> impl IntoResponse {
    let scope = match resolve_viewer_scope(&ctx, &jar, &headers).await {
        Ok(viewer) => viewer.organization_id().unwrap_or("__none__").to_string(),
        Err(_) => "__none__".to_string(),
    };
    ctx.scoped(scope).realtime.sse_stream(STATUS_REALTIME_TOPIC)
}

#[cfg(test)]
mod tests {
    use axum::http::header;

    #[tokio::test]
    async fn streams_text_event_stream_content_type() {
        let app = crate::test_app().await;
        // Signal shutdown before subscribing; verified fixed in slabs-realtime v0.14.1.
        app.ctx.realtime.shutdown();

        let res = app.get("/stream/status").await;
        res.assert_ok();
        let ct = res
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            ct.starts_with("text/event-stream"),
            "expected text/event-stream content-type, got {ct:?}"
        );
    }
}
