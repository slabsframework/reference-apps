use serde::Deserialize;
use serde_json::{json, Value};
use slabs::prelude::*;
use std::collections::HashSet;

pub fn job() -> JobDef {
    JobDef::new("notify_mentions", run)
        .queue("notifications")
        .summary("Extract @handle mentions from a message and notify mentioned room members via email and realtime")
}

#[derive(Debug, Deserialize)]
struct Payload {
    message_id: String,
    room_id: String,
    author_id: String,
    author_name: String,
    body: String,
}

async fn run(ctx: AppCtx, raw: Value) -> SlabResult<()> {
    let payload: Payload = serde_json::from_value(raw)
        .map_err(|e| SlabError::bad_request(format!("invalid payload: {e}")))?;

    let handles = extract_handles(&payload.body);
    if handles.is_empty() {
        return Ok(());
    }

    let room_name: Option<(String,)> = sqlx::query_as("SELECT name FROM rooms WHERE id = ?")
        .bind(&payload.room_id)
        .fetch_optional(ctx.db.pool())
        .await?;
    let room_name = room_name
        .map(|(n,)| n)
        .unwrap_or_else(|| "a room".to_string());

    for handle in handles {
        let recipient: Option<(String, String, String)> = sqlx::query_as(
            "SELECT u.id, u.name, u.email
             FROM users u
             JOIN memberships m ON m.user_id = u.id
             WHERE u.handle = ?
               AND m.room_id = ?
               AND u.id != ?
               AND m.involvement != 'nothing'",
        )
        .bind(&handle)
        .bind(&payload.room_id)
        .bind(&payload.author_id)
        .fetch_optional(ctx.db.pool())
        .await?;

        let Some((recipient_id, recipient_name, recipient_email)) = recipient else {
            continue;
        };

        let from = std::env::var("SLABS_MAIL_FROM")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| ctx.mail.default_from().to_string());

        ctx.mail
            .send(Email {
                from,
                to: recipient_email,
                subject: format!("{} mentioned you in #{}", payload.author_name, room_name),
                text_body: format!(
                    "Hi {recipient_name},\n\n{} wrote in #{room_name}:\n\n> {}\n",
                    payload.author_name, payload.body
                ),
                html_body: None,
            })
            .await?;

        ctx.realtime.publish_json(
            &format!("user:{recipient_id}"),
            "mention",
            &json!({
                "message_id": payload.message_id,
                "room_id": payload.room_id,
                "room_name": room_name,
                "author_name": payload.author_name,
                "body": payload.body,
            }),
        );
    }

    Ok(())
}

fn extract_handles(body: &str) -> HashSet<String> {
    let mut handles = HashSet::new();
    for token in body.split_whitespace() {
        if let Some(rest) = token.strip_prefix('@') {
            let clean: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !clean.is_empty() {
                handles.insert(clean.to_lowercase());
            }
        }
    }
    handles
}
