use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    response::IntoResponse,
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
    jar: CookieJar,
    Path(room_id): Path<String>,
    ws: WebSocketUpgrade,
) -> SlabResult<impl IntoResponse> {
    let session = ctx.auth.require_session(&jar).await?;

    let user_name: Option<(String,)> = sqlx::query_as(
        "SELECT u.name
         FROM users u
         JOIN rooms r ON r.id = ?
         LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = u.id
         WHERE u.id = ? AND (r.kind = 'open' OR m.id IS NOT NULL)",
    )
    .bind(&room_id)
    .bind(&session.user_id)
    .fetch_optional(ctx.db.pool())
    .await?;

    let Some((user_name,)) = user_name else {
        return Err(SlabError::forbidden("no access to this room"));
    };

    Ok(ws.on_upgrade(move |socket| serve_socket(socket, ctx, room_id, user_name)))
}

async fn serve_socket(socket: WebSocket, ctx: AppCtx, room_id: String, user_name: String) {
    let topic = format!("room:{room_id}");
    let mut rx = ctx.realtime.subscribe(&topic);
    let (mut sender, mut receiver) = socket.split();

    let send_task = tokio::spawn(async move {
        while let Ok(msg) = rx.recv().await {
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
    });

    let realtime = ctx.realtime.clone();
    let recv_task = tokio::spawn(async move {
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
        _ = send_task => {},
        _ = recv_task => {},
    }
}
