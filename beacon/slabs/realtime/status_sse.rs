use axum::{extract::State, response::IntoResponse};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/stream/status", handle)
        .name("realtime.status_sse")
        .summary("Stream live global status updates over Server-Sent Events")
        .public()
}

async fn handle(State(ctx): State<AppCtx>) -> impl IntoResponse {
    ctx.realtime.sse_stream("status:global")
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
