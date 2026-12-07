use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::IntoResponse,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

/// Open live streams one user may hold, enough for several tabs.
const SSE_MAX_PER_USER: usize = 10;
/// Open live streams the whole server accepts.
const SSE_MAX_GLOBAL: usize = 1_000;

pub fn slab() -> SlabDef {
    SlabDef::get("/boards/{board_id}/events", handle)
        .name("boards.board_sse")
        .summary("Server-Sent Events live stream for card updates on a board")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(board_id): Path<String>,
) -> SlabResult<impl IntoResponse> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;

    let allowed: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&board_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    if allowed.is_none() {
        return Err(SlabError::forbidden("no access to this board"));
    }

    let guard =
        ctx.realtime
            .acquire_sse_slot(&principal.user_id, SSE_MAX_PER_USER, SSE_MAX_GLOBAL)?;
    Ok(ctx
        .realtime
        .scoped(&board_id)
        .sse_stream_guarded("events", guard))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn streams_sse_for_board_member_and_rejects_unauthenticated() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "sse@example.com" }),
        )
        .await;
        let code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let auth_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "sse@example.com", "code": code, "name": "Sse" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let user: Value = auth_res.json();
        let board_id = user["default_board_id"].as_str().unwrap().to_string();

        let unauth = app.get(&format!("/boards/{board_id}/events")).await;
        assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

        let missing = app
            .get_with_cookie("/boards/brd_nonexistent/events", &cookie)
            .await;
        assert_eq!(missing.status, StatusCode::FORBIDDEN);

        // A user who already holds the per-user maximum gets 429 until a stream closes.
        let user_id = user["user_id"].as_str().unwrap().to_string();
        let held: Vec<_> = (0..super::SSE_MAX_PER_USER)
            .map(|_| {
                app.ctx
                    .realtime
                    .acquire_sse_slot(&user_id, super::SSE_MAX_PER_USER, super::SSE_MAX_GLOBAL)
                    .unwrap()
            })
            .collect();
        let capped = app
            .get_with_cookie(&format!("/boards/{board_id}/events"), &cookie)
            .await;
        assert_eq!(capped.status, StatusCode::TOO_MANY_REQUESTS);
        drop(held);
        assert_eq!(app.ctx.realtime.active_sse_connections(), 0);

        // Bind an ephemeral loopback server so we can read SSE headers without collecting an infinite body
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
            "GET /boards/{board_id}/events HTTP/1.1\r\nHost: {addr}\r\nCookie: {cookie}\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.unwrap();

        let mut buf = [0u8; 1024];
        let n = stream.read(&mut buf).await.unwrap();
        let head = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
        assert!(head.starts_with("http/1.1 200 ok\r\n"), "got: {head}");
        assert!(
            head.contains("content-type: text/event-stream"),
            "got: {head}"
        );
        assert_eq!(app.ctx.realtime.active_sse_connections(), 1);

        server.abort();
    }
}
