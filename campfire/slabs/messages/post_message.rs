use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

const MAX_MESSAGE_BODY_CHARS: usize = 10_000;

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
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let session = ctx.auth.require_session(&jar).await?;
    let body = input.body.trim();
    let attachment_blob_id = input
        .attachment_blob_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut v = Validate::new();
    v.check(
        "body",
        !body.is_empty() || attachment_blob_id.is_some(),
        "message body or attachment is required",
    )
    .max_len("body", body, MAX_MESSAGE_BODY_CHARS);
    v.finish()?;

    let mut tx = ctx.db.begin().await?;

    let member_and_account: Option<(String, String)> = sqlx::query_as(
        "SELECT u.name, u.account_id
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         JOIN rooms r ON r.id = m.room_id
         WHERE m.room_id = ? AND m.user_id = ? AND r.account_id = u.account_id",
    )
    .bind(&room_id)
    .bind(&session.user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((author_name, account_id)) = member_and_account else {
        return Err(SlabError::forbidden(
            "you must join this room before posting",
        ));
    };

    if let Some(blob_id) = attachment_blob_id {
        let owns_blob: Option<(i64,)> = sqlx::query_as(
            "SELECT 1
             FROM upload_owners uo
             JOIN slabs_blobs b ON b.id = uo.blob_id
             WHERE uo.blob_id = ?
               AND uo.user_id = ?
               AND uo.account_id = ?
               AND b.scope = 'campfire_upload'",
        )
        .bind(blob_id)
        .bind(&session.user_id)
        .bind(&account_id)
        .fetch_optional(&mut *tx)
        .await?;

        if owns_blob.is_none() {
            return Err(SlabError::forbidden(
                "attachment does not exist or is not owned by the caller",
            ));
        }
    }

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
    .bind(attachment_blob_id)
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

    let topic = format!("room:{room_id}");
    ctx.realtime
        .publish_json(&topic, "message.created", &message);

    let html_markup = crate::discovered_slabs::_layout::render_message(
        &crate::discovered_slabs::_layout::MessageView {
            id: &message.id,
            author_id: message.user_id.as_deref(),
            author_name: &message.author_name,
            body: &message.body,
            created_at: &message.created_at,
            attachment_blob_id: message.attachment_blob_id.as_deref(),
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

        // Realtime JSON and SSE HTML broadcasts arrived
        let evt = rx
            .try_recv()
            .expect("expected realtime message.created event");
        assert_eq!(evt.event, "message.created");
        assert!(evt.data.contains("check out Slabs!"));

        let html_evt = rx
            .try_recv()
            .expect("expected SSE HTML message-created event");
        assert_eq!(html_evt.event, "message-created");
        assert!(html_evt.data.contains("check out Slabs!"));
        assert!(html_evt.data.contains("cf-msg"));

        // Drain mention job and verify outbox email
        let drained = app.drain_jobs().await;
        assert_eq!(drained, 1);

        let emails = app.sent_emails().await;
        assert!(emails
            .iter()
            .any(|e| e.to_addr == "jason@example.com" && e.subject.contains("mentioned you")));
    }
}
