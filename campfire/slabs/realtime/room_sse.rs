use axum::{
    extract::{Path, State},
    response::IntoResponse,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_limits::{MAX_SSE_GLOBAL, MAX_SSE_PER_USER};

pub fn slab() -> SlabDef {
    SlabDef::get("/rooms/{room_id}/events", handle)
        .name("realtime.room_sse")
        .summary("Server-Sent Events (SSE) live stream for messages and boosts in a room")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(room_id): Path<String>,
) -> SlabResult<impl IntoResponse> {
    let session = ctx.auth.require_session(&jar).await?;

    let allowed: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM rooms r
         JOIN users u ON u.id = ?
         LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = u.id
         WHERE r.id = ?
           AND r.account_id = u.account_id
           AND (r.kind = 'open' OR m.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&room_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    if allowed.is_none() {
        return Err(SlabError::forbidden("no access to this room"));
    }

    let guard =
        ctx.realtime
            .acquire_sse_slot(&session.user_id, MAX_SSE_PER_USER, MAX_SSE_GLOBAL)?;
    Ok(ctx
        .realtime
        .sse_stream_guarded(&format!("room:{room_id}"), guard))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn room_sse_enforces_access_and_streams_published_events() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "SSE HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let admin_cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let general_id = setup["general_room_id"].as_str().unwrap();
        let join_code = setup["join_code"].as_str().unwrap();

        let anon = app.get(&format!("/rooms/{general_id}/events")).await;
        assert_eq!(anon.status, StatusCode::UNAUTHORIZED);

        let closed: Value = app
            .post_json_with_cookie(
                "/api/rooms",
                &admin_cookie,
                &json!({ "name": "Secret", "kind": "closed" }),
            )
            .await
            .json();
        let closed_id = closed["id"].as_str().unwrap();

        let bob_res = app
            .post_json(
                "/api/auth/sign-up",
                &json!({
                    "join_code": join_code,
                    "name": "Bob",
                    "handle": "bob",
                    "email": "bob@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let bob_cookie = bob_res.session_cookie().unwrap();

        let denied = app
            .get_with_cookie(&format!("/rooms/{closed_id}/events"), &bob_cookie)
            .await;
        assert_eq!(denied.status, StatusCode::FORBIDDEN);

        // Authorized SSE stream over an ephemeral loopback listener
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = app.router.clone();
        #[expect(
            clippy::disallowed_methods,
            reason = "ephemeral loopback test server for live SSE stream verification"
        )]
        let server = tokio::spawn(async move {
            if let Err(err) = axum::serve(listener, router).await {
                tracing::debug!(error = %err, "ephemeral SSE test server stopped");
            }
        });

        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET /rooms/{general_id}/events HTTP/1.1\r\nHost: 127.0.0.1\r\nCookie: {admin_cookie}\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.unwrap();

        let mut buf = vec![0u8; 4096];
        let mut received = String::new();
        let n = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buf))
            .await
            .unwrap()
            .unwrap();
        received.push_str(&String::from_utf8_lossy(&buf[..n]));
        assert!(received.starts_with("HTTP/1.1 200 OK"));
        assert!(received.to_ascii_lowercase().contains("text/event-stream"));

        app.ctx.realtime.publish_html(
            &format!("room:{general_id}"),
            "message-created",
            "<p>live-sse</p>",
        );

        let n = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buf))
            .await
            .unwrap()
            .unwrap();
        received.push_str(&String::from_utf8_lossy(&buf[..n]));
        assert!(received.contains("event: message-created"));
        assert!(received.contains("<p>live-sse</p>"));

        server.abort();
    }

    #[tokio::test]
    async fn room_sse_caps_concurrent_streams_per_user() {
        use crate::discovered_slabs::_limits::{MAX_SSE_GLOBAL, MAX_SSE_PER_USER};

        let app = crate::test_app().await;
        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "SSE Cap HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let general_id = setup["general_room_id"].as_str().unwrap();
        let admin_user_id = setup["admin_user_id"].as_str().unwrap();

        let mut guards: Vec<_> = (0..MAX_SSE_PER_USER)
            .map(|_| {
                app.ctx
                    .realtime
                    .acquire_sse_slot(admin_user_id, MAX_SSE_PER_USER, MAX_SSE_GLOBAL)
                    .unwrap()
            })
            .collect();

        let blocked = app
            .get_with_cookie(&format!("/rooms/{general_id}/events"), &cookie)
            .await;
        assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);

        // Dropping one stream frees a slot immediately.
        guards.pop();
        app.ctx
            .realtime
            .acquire_sse_slot(admin_user_id, MAX_SSE_PER_USER, MAX_SSE_GLOBAL)
            .unwrap();
    }
}
