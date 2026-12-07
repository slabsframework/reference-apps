use axum::{extract::State, http::HeaderMap, response::IntoResponse};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{resolve_viewer_scope, status_realtime_channel};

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
    let channel = match resolve_viewer_scope(&ctx, &jar, &headers).await {
        Ok(viewer) => match viewer.organization_id() {
            Some(org_id) => status_realtime_channel(org_id),
            None => "status:none".to_string(),
        },
        Err(_) => "status:none".to_string(),
    };
    ctx.realtime.sse_stream(&channel)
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
