use axum::{extract::State, http::HeaderMap, response::IntoResponse};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_limits::{MAX_SSE_GLOBAL, MAX_SSE_PER_IP};
use crate::discovered_slabs::_organizations::{resolve_viewer_scope, STATUS_REALTIME_TOPIC};

pub fn slab() -> SlabDef {
    SlabDef::get("/stream/status", handle)
        .name("realtime.status_sse")
        .summary("Stream live organization status updates over Server-Sent Events")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    headers: HeaderMap,
) -> SlabResult<impl IntoResponse> {
    let guard = ctx
        .realtime
        .acquire_sse_slot(&ip, MAX_SSE_PER_IP, MAX_SSE_GLOBAL)?;

    let scope = match resolve_viewer_scope(&ctx, &jar, &headers).await {
        Ok(viewer) => viewer.organization_id().unwrap_or("__none__").to_string(),
        Err(_) => "__none__".to_string(),
    };
    Ok(ctx
        .scoped(scope)
        .realtime
        .sse_stream_guarded(STATUS_REALTIME_TOPIC, guard))
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};

    use crate::discovered_slabs::_limits::{MAX_SSE_GLOBAL, MAX_SSE_PER_IP};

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

    #[tokio::test]
    async fn rejects_excess_concurrent_sse_connections_per_ip() {
        let app = crate::test_app().await;
        app.ctx.realtime.shutdown();

        let mut guards = Vec::new();
        for _ in 0..MAX_SSE_PER_IP {
            guards.push(
                app.ctx
                    .realtime
                    .acquire_sse_slot("127.0.0.1", MAX_SSE_PER_IP, MAX_SSE_GLOBAL)
                    .unwrap(),
            );
        }

        let blocked = app.get("/stream/status").await;
        blocked.assert_status(StatusCode::TOO_MANY_REQUESTS);

        // Dropping one active connection frees a slot immediately.
        guards.pop();
        app.get("/stream/status").await.assert_ok();
    }
}
