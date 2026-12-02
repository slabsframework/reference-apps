use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/rooms/{room_id}/messages", handle)
        .name("messages.post_message")
        .summary("Post a message in a room inside an atomic transaction, enqueue @mention notifications, and broadcast via realtime")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub body: String,
    pub attachment_blob_id: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Output {
    pub id: String,
    pub room_id: String,
    pub user_id: Option<String>,
    pub author_name: String,
    pub body: String,
    pub attachment_blob_id: Option<String>,
    pub created_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(room_id): Path<String>,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let session = ctx.auth.require_session(&jar).await?;
    let body = input.body.trim();
    if body.is_empty() && input.attachment_blob_id.is_none() {
        return Err(SlabError::validation(
            "body",
            "message body or attachment is required",
        ));
    }

    let mut tx = ctx.db.begin().await?;

    let member_and_name: Option<(String,)> = sqlx::query_as(
        "SELECT u.name
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         WHERE m.room_id = ? AND m.user_id = ?",
    )
    .bind(&room_id)
    .bind(&session.user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((author_name,)) = member_and_name else {
        return Err(SlabError::forbidden(
            "you must join this room before posting",
        ));
    };

    let message_id = id::new("msg");
    sqlx::query(
        "INSERT INTO messages (id, room_id, user_id, author_name, body, attachment_blob_id)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&message_id)
    .bind(&room_id)
    .bind(&session.user_id)
    .bind(&author_name)
    .bind(body)
    .bind(&input.attachment_blob_id)
    .execute(&mut *tx)
    .await?;

    let message: Output = sqlx::query_as(
        "SELECT id, room_id, user_id, author_name, body, attachment_blob_id, created_at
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
                    "author_id": session.user_id,
                    "author_name": author_name,
                    "body": message.body,
                }),
            )
            .await?;
    }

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
    async fn posting_message_broadcasts_realtime_and_notifies_mentions() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Signal",
                    "admin_name": "David",
                    "admin_handle": "dhh",
                    "admin_email": "dhh@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let dhh_cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let room_id = setup["general_room_id"].as_str().unwrap();
        let join_code = setup["join_code"].as_str().unwrap();

        // Second member joins
        app.post_json(
            "/api/auth/sign-up",
            &json!({
                "join_code": join_code,
                "name": "Jason",
                "handle": "jason",
                "email": "jason@example.com",
                "password": "password123"
            }),
        )
        .await;
        app.drain_jobs().await; // drain welcome email

        let mut rx = app.ctx.realtime.subscribe(&format!("room:{room_id}"));

        let post_res = app
            .post_json_with_cookie(
                &format!("/api/rooms/{room_id}/messages"),
                &dhh_cookie,
                &json!({ "body": "Hey @jason check out Slabs!" }),
            )
            .await;
        assert_eq!(post_res.status, StatusCode::CREATED);

        // Realtime broadcast arrived
        let evt = rx
            .try_recv()
            .expect("expected realtime message.created event");
        assert_eq!(evt.event, "message.created");
        assert!(evt.data.contains("check out Slabs!"));

        // Drain mention job and verify outbox email
        let drained = app.drain_jobs().await;
        assert_eq!(drained, 1);

        let emails = app.sent_emails().await;
        assert!(emails
            .iter()
            .any(|e| e.to_addr == "jason@example.com" && e.subject.contains("mentioned you")));
    }
}
