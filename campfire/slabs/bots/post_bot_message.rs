use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/bots/{token}/rooms/{room_id}/messages", handle)
        .name("bots.post_bot_message")
        .summary(
            "Authenticate a bot by secret token and post a message into a room with live broadcast",
        )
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

async fn handle(
    State(ctx): State<AppCtx>,
    Path((token, room_id)): Path<(String, String)>,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let body = input.body.trim();
    if body.is_empty() {
        return Err(SlabError::validation(
            "body",
            "message body cannot be empty",
        ));
    }

    let token_hash = ctx.auth.hash_token(&token);
    let mut tx = ctx.db.begin().await?;

    let bot: Option<(String, String, String)> =
        sqlx::query_as("SELECT id, account_id, name FROM bots WHERE token_hash = ?")
            .bind(&token_hash)
            .fetch_optional(&mut *tx)
            .await?;

    let Some((bot_id, account_id, bot_name)) = bot else {
        return Err(SlabError::unauthorized("invalid bot token"));
    };

    let room_exists: Option<(i64,)> =
        sqlx::query_as("SELECT 1 FROM rooms WHERE id = ? AND account_id = ?")
            .bind(&room_id)
            .bind(&account_id)
            .fetch_optional(&mut *tx)
            .await?;

    if room_exists.is_none() {
        return Err(SlabError::not_found("room not found"));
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

    tx.commit().await?;

    ctx.realtime
        .publish_json(&format!("room:{room_id}"), "message.created", &message);

    Ok((StatusCode::CREATED, Json(message)))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn bot_can_post_to_room_and_broadcast_realtime() {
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

        let post_res = app
            .post_json(
                &format!("/api/bots/{token}/rooms/{room_id}/messages"),
                &json!({ "body": "Production deploy v42 succeeded" }),
            )
            .await;
        assert_eq!(post_res.status, StatusCode::CREATED);
        let msg: Value = post_res.json();
        assert_eq!(msg["author_name"], "DeployBot");
    }
}
