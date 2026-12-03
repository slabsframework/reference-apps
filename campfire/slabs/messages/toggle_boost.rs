use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/messages/{message_id}/boosts", handle)
        .name("messages.toggle_boost")
        .summary("Toggle an emoji boost on a message and broadcast realtime update")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub emoji: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub message_id: String,
    pub emoji: String,
    pub active: bool,
    pub count: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(message_id): Path<String>,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let session = ctx.auth.require_session(&jar).await?;
    let emoji = input.emoji.trim();
    if emoji.is_empty() || emoji.chars().count() > 16 {
        return Err(SlabError::validation("emoji", "must be 1..=16 characters"));
    }

    let mut tx = ctx.db.begin().await?;

    let room_id: Option<(String,)> = sqlx::query_as(
        "SELECT m.room_id
         FROM messages m
         JOIN rooms r ON r.id = m.room_id
         JOIN users u ON u.id = ?
         JOIN memberships mem ON mem.room_id = m.room_id AND mem.user_id = u.id
         WHERE m.id = ? AND r.account_id = u.account_id",
    )
    .bind(&session.user_id)
    .bind(&message_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((room_id,)) = room_id else {
        return Err(SlabError::not_found("message not found or inaccessible"));
    };

    let existing: Option<(String,)> =
        sqlx::query_as("SELECT id FROM boosts WHERE message_id = ? AND user_id = ? AND emoji = ?")
            .bind(&message_id)
            .bind(&session.user_id)
            .bind(emoji)
            .fetch_optional(&mut *tx)
            .await?;

    let active = if let Some((boost_id,)) = existing {
        sqlx::query("DELETE FROM boosts WHERE id = ?")
            .bind(&boost_id)
            .execute(&mut *tx)
            .await?;
        false
    } else {
        let boost_id = id::new("bst");
        sqlx::query("INSERT INTO boosts (id, message_id, user_id, emoji) VALUES (?, ?, ?, ?)")
            .bind(&boost_id)
            .bind(&message_id)
            .bind(&session.user_id)
            .bind(emoji)
            .execute(&mut *tx)
            .await?;
        true
    };

    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM boosts WHERE message_id = ? AND emoji = ?")
            .bind(&message_id)
            .bind(emoji)
            .fetch_one(&mut *tx)
            .await?;

    tx.commit().await?;

    let output = Output {
        message_id,
        emoji: emoji.to_string(),
        active,
        count,
    };

    ctx.realtime
        .publish_json(&format!("room:{room_id}"), "boost.updated", &output);

    Ok((StatusCode::OK, Json(output)))
}
