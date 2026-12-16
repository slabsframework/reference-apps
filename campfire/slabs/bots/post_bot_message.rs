use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

const MAX_BOT_MESSAGE_BODY_CHARS: usize = 10_000;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/bots/rooms/{room_id}/messages", handle)
        .name("bots.post_bot_message")
        .summary(
            "Authenticate a bot via Authorization: Bearer <token> and post a message into an open room with live broadcast",
        )
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub body: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Output {
    pub id: String,
    pub room_id: String,
    pub bot_id: Option<String>,
    pub author_name: String,
    pub body: String,
    pub created_at: String,
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let Some(token) = extract_bearer_token(&headers) else {
        ctx.rate_limit.check_in("bot_msg_ip", &ip, 60, 60)?;
        return Err(SlabError::unauthorized(
            "missing Authorization: Bearer <token> header",
        ));
    };

    let token_hash = ctx.auth.hash_token(token);
    ctx.rate_limit.check_in("bot_msg_ip", &ip, 60, 60)?;
    ctx.rate_limit
        .check_in("bot_msg_token", &token_hash, 60, 60)?;

    let bot: Option<(String, String, String)> =
        sqlx::query_as("SELECT id, account_id, name FROM bots WHERE token_hash = ?")
            .bind(&token_hash)
            .fetch_optional(ctx.db.reader())
            .await?;

    let Some((bot_id, account_id, bot_name)) = bot else {
        return Err(SlabError::unauthorized("invalid bot token"));
    };

    ctx.rate_limit.check_in("bot_msg_bot", &bot_id, 60, 60)?;

    let body = input.body.trim();
    let mut v = Validate::new();
    v.required("body", body)
        .max_len("body", body, MAX_BOT_MESSAGE_BODY_CHARS);
    v.finish()?;

    let mut tx = ctx.db.begin().await?;

    let room_exists: Option<(i64,)> =
        sqlx::query_as("SELECT 1 FROM rooms WHERE id = ? AND account_id = ? AND kind = 'open'")
            .bind(&room_id)
            .bind(&account_id)
            .fetch_optional(&mut *tx)
            .await?;

    if room_exists.is_none() {
        return Err(SlabError::not_found("room not found or not open to bots"));
    }

    let message_id = id::new("msg");
    sqlx::query(
        "INSERT INTO messages (id, room_id, bot_id, author_name, body)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&message_id)
    .bind(&room_id)
    .bind(&bot_id)
    .bind(&bot_name)
    .bind(body)
    .execute(&mut *tx)
    .await?;

    let message: Output = sqlx::query_as(
        "SELECT id, room_id, bot_id, author_name, body, created_at
         FROM messages
         WHERE id = ?",
    )
    .bind(&message_id)
    .fetch_one(&mut *tx)
    .await?;

    if body.contains('@') {
        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "notify_mentions",
                json!({
                    "message_id": message.id,
                    "room_id": message.room_id,
                    "author_id": bot_id,
                    "author_name": bot_name,
                    "body": message.body,
                }),
            )
            .await?;
    }

    tx.commit().await?;

    let topic = format!("room:{room_id}");
    ctx.realtime
        .publish_json(&topic, "message.created", &message);

    let html_markup = crate::discovered_slabs::_layout::render_message(
        &crate::discovered_slabs::_layout::MessageView {
            id: &message.id,
            author_id: None,
            author_name: &message.author_name,
            body: &message.body,
            created_at: &message.created_at,
            attachment_blob_id: None,
            boosts: Some(&[]),
            is_me: false,
            is_threaded: false,
            day_separator: None,
        },
    );
    ctx.realtime
        .publish_html(&topic, "message-created", html_markup.into_string());

    Ok((StatusCode::CREATED, Json(message)))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn bot_posts_with_bearer_token_to_open_room_and_cannot_post_to_closed_room() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Ops",
                    "admin_name": "Admin",
                    "admin_handle": "admin",
                    "admin_email": "admin@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let room_id = setup["general_room_id"].as_str().unwrap();

        let bot_res = app
            .post_json_with_cookie("/api/bots", &cookie, &json!({ "name": "DeployBot" }))
            .await;
        assert_eq!(bot_res.status, StatusCode::CREATED);
        let bot: Value = bot_res.json();
        let token = bot["token"].as_str().unwrap();

        // Invalid bot token returns 401 even when body is empty (auth runs before validation).
        let bad_token = app
            .post_json_with_bearer(
                &format!("/api/bots/rooms/{room_id}/messages"),
                "not-a-valid-token",
                &json!({ "body": "   " }),
            )
            .await;
        assert_eq!(bad_token.status, StatusCode::UNAUTHORIZED);

        let mut rx = app.ctx.realtime.subscribe(&format!("room:{room_id}"));

        let post_res = app
            .post_json_with_bearer(
                &format!("/api/bots/rooms/{room_id}/messages"),
                token,
                &json!({ "body": "Production deploy v42 succeeded @admin" }),
            )
            .await;
        assert_eq!(post_res.status, StatusCode::CREATED);
        let msg: Value = post_res.json();
        assert_eq!(msg["author_name"], "DeployBot");

        // Broadcasts both JSON and SSE HTML for live browser rooms.
        let json_evt = rx.try_recv().expect("expected message.created JSON event");
        assert_eq!(json_evt.event, "message.created");
        let html_evt = rx
            .try_recv()
            .expect("expected message-created SSE HTML event");
        assert_eq!(html_evt.event, "message-created");
        assert!(html_evt.data.contains("DeployBot"));
        assert!(html_evt.data.contains("Production deploy v42 succeeded"));

        // Bot @mentions enqueue notify_mentions and deliver email.
        assert_eq!(app.drain_jobs().await, 1);
        let emails = app.sent_emails().await;
        assert!(emails
            .iter()
            .any(|e| e.to_addr == "admin@example.com" && e.subject.contains("DeployBot")));

        // Bots cannot post into closed rooms
        let closed: Value = app
            .post_json_with_cookie(
                "/api/rooms",
                &cookie,
                &json!({ "name": "Private", "kind": "closed" }),
            )
            .await
            .json();
        let closed_id = closed["id"].as_str().unwrap();

        let closed_res = app
            .post_json_with_bearer(
                &format!("/api/bots/rooms/{closed_id}/messages"),
                token,
                &json!({ "body": "Should fail" }),
            )
            .await;
        assert_eq!(closed_res.status, StatusCode::NOT_FOUND);
    }
}
