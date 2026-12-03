use axum::{
    extract::{
        ws::{rejection::WebSocketUpgradeRejection, Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/rooms/{room_id}/ws", handle)
        .name("realtime.room_ws")
        .summary("Bidirectional WebSocket stream for a room (live broadcasts + typing indicators)")
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    Path(room_id): Path<String>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> SlabResult<Response> {
    if !slabs::realtime::validate_ws_origin(&headers, &ctx.config.cors_origins) {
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

    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => return Ok(rejection.into_response()),
    };

    Ok(ws
        .max_message_size(slabs::realtime::MAX_WS_MESSAGE_BYTES)
        .max_frame_size(slabs::realtime::MAX_WS_FRAME_BYTES)
        .on_upgrade(move |socket| serve_socket(socket, ctx, room_id, user_name)))
}

async fn serve_socket(socket: WebSocket, ctx: AppCtx, room_id: String, user_name: String) {
    let topic = format!("room:{room_id}");
    let mut rx = ctx.realtime.subscribe(&topic);
    let (mut sender, mut receiver) = socket.split();

    let room_id_send = room_id.clone();
    let mut send_task = tokio::spawn(async move {
        let mut ping_interval = tokio::time::interval(std::time::Duration::from_secs(25));
        ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ping_interval.tick().await;
        loop {
            tokio::select! {
                _ = ping_interval.tick() => {
                    if sender.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                }
                recv = rx.recv() => match recv {
                    Ok(msg) => {
                        let envelope = json!({
                            "event": msg.event,
                            "data": serde_json::from_str::<serde_json::Value>(&msg.data)
                                .unwrap_or(serde_json::Value::String(msg.data)),
                        });
                        if sender
                            .send(Message::Text(envelope.to_string().into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(room_id = %room_id_send, skipped, "websocket subscriber lagged");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    });

    let realtime = ctx.realtime.clone();
    let mut recv_task = tokio::spawn(async move {
        while let Some(Ok(Message::Text(text))) = receiver.next().await {
            if text.trim() == "typing" {
                realtime.publish_json(
                    &topic,
                    "presence.typing",
                    &json!({ "user_name": user_name }),
                );
            }
        }
    });

    tokio::select! {
        _ = &mut send_task => {
            recv_task.abort();
        }
        _ = &mut recv_task => {
            send_task.abort();
        }
    }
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
}
