use axum::{
    extract::{
        ws::{rejection::WebSocketUpgradeRejection, WebSocketUpgrade},
        Path, State,
    },
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_limits::{
    MAX_WS_GLOBAL, MAX_WS_MESSAGES_PER_WINDOW, MAX_WS_PER_USER, WS_MESSAGE_WINDOW_SECS,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/rooms/{room_id}/ws", handle)
        .name("realtime.room_ws")
        .summary(
            "Bidirectional WebSocket stream for a room (live broadcasts, presence, and typing indicators)",
        )
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    Path(room_id): Path<String>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> SlabResult<Response> {
    if !validate_ws_origin(&headers, &ctx.config.cors_origins) {
        return Err(SlabError::forbidden("cross-origin websocket rejected"));
    }

    let session = ctx.auth.require_session(&jar).await?;

    let user_name: Option<(String,)> = sqlx::query_as(
        "SELECT u.name
         FROM users u
         JOIN rooms r ON r.id = ? AND r.account_id = u.account_id
         LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = u.id
         WHERE u.id = ? AND (r.kind = 'open' OR m.id IS NOT NULL)",
    )
    .bind(&room_id)
    .bind(&session.user_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    let Some((user_name,)) = user_name else {
        return Err(SlabError::forbidden("no access to this room"));
    };

    let ws_guard =
        ctx.realtime
            .acquire_ws_slot(&session.user_id, MAX_WS_PER_USER, MAX_WS_GLOBAL)?;

    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => return Ok(rejection.into_response()),
    };

    let topic = format!("room:{room_id}");
    Ok(ctx
        .realtime
        .ws_stream(ws, topic)
        .with_guard(ws_guard)
        .max_messages_per_window(MAX_WS_MESSAGES_PER_WINDOW, WS_MESSAGE_WINDOW_SECS)
        .presence(session.user_id.clone(), json!({ "name": &user_name }))
        .on_text(move |peer, text| {
            let user_name = user_name.clone();
            async move {
                if text.trim() == "typing" {
                    peer.publish_json("presence.typing", &json!({ "user_name": user_name }));
                }
            }
        }))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::{json, Value};

    #[tokio::test]
    async fn rejects_cross_origin_websocket_upgrade_against_cswsh() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "WS Test",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let room_id = setup["general_room_id"].as_str().unwrap();

        let evil_req = Request::builder()
            .method(Method::GET)
            .uri(format!("/rooms/{room_id}/ws"))
            .header(header::HOST, "campfire.example.com")
            .header(header::ORIGIN, "https://evil.attacker")
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();

        let res = app.request(evil_req).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
        assert!(res.text().contains("cross-origin websocket rejected"));

        // Also reject missing Origin header
        let missing_origin_req = Request::builder()
            .method(Method::GET)
            .uri(format!("/rooms/{room_id}/ws"))
            .header(header::HOST, "campfire.example.com")
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();

        let missing_res = app.request(missing_origin_req).await;
        assert_eq!(missing_res.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn room_presence_tracks_members_and_renders_online_indicator() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Presence HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let room_id = setup["general_room_id"].as_str().unwrap();
        let admin_user_id = setup["admin_user_id"].as_str().unwrap();

        // Same-origin non-upgrade request passes origin + auth + membership checks and reaches upgrade extractor
        let non_upgrade = Request::builder()
            .method(Method::GET)
            .uri(format!("/rooms/{room_id}/ws"))
            .header(header::HOST, "campfire.example.com")
            .header(header::ORIGIN, "https://campfire.example.com")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();
        let non_upgrade_res = app.request(non_upgrade).await;
        assert_eq!(non_upgrade_res.status, StatusCode::BAD_REQUEST);

        let topic = format!("room:{room_id}");
        assert!(app.ctx.realtime.list_presence(&topic).is_empty());

        let guard =
            app.ctx
                .realtime
                .track_presence(&topic, admin_user_id, json!({ "name": "Alice" }));
        let entries = app.ctx.realtime.list_presence(&topic);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].key, admin_user_id);
        assert_eq!(entries[0].meta["name"], "Alice");

        let room_html = app
            .get_with_cookie(&format!("/rooms/{room_id}"), &cookie)
            .await;
        assert_eq!(room_html.status, StatusCode::OK);
        let body = room_html.text();
        assert!(body.contains("data-room-presence=\"1\""));
        assert!(body.contains("1 online"));
        assert!(body.contains("Online now (1)"));

        drop(guard);
        assert!(app.ctx.realtime.list_presence(&topic).is_empty());
    }

    #[tokio::test]
    async fn caps_concurrent_websocket_connections_per_user() {
        use crate::discovered_slabs::_limits::{MAX_WS_GLOBAL, MAX_WS_PER_USER};

        let app = crate::test_app().await;
        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "WS Cap HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let room_id = setup["general_room_id"].as_str().unwrap();
        let admin_user_id = setup["admin_user_id"].as_str().unwrap();

        let _guards: Vec<_> = (0..MAX_WS_PER_USER)
            .map(|_| {
                app.ctx
                    .realtime
                    .acquire_ws_slot(admin_user_id, MAX_WS_PER_USER, MAX_WS_GLOBAL)
                    .unwrap()
            })
            .collect();

        let req = Request::builder()
            .method(Method::GET)
            .uri(format!("/rooms/{room_id}/ws"))
            .header(header::HOST, "campfire.example.com")
            .header(header::ORIGIN, "https://campfire.example.com")
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();
        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    }
}
