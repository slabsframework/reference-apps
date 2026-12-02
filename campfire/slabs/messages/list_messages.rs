use axum::{
    extract::{Path, Query, State},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;
use std::collections::HashMap;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/rooms/{room_id}/messages", handle)
        .name("messages.list_messages")
        .summary("List recent messages in a room with aggregated emoji boosts")
}

#[derive(Debug, Deserialize)]
pub struct Params {
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    50
}

#[derive(Debug, Serialize)]
pub struct BoostCount {
    pub emoji: String,
    pub count: i64,
}

#[derive(Debug, Serialize)]
pub struct MessageItem {
    pub id: String,
    pub room_id: String,
    pub author_name: String,
    pub body: String,
    pub attachment_blob_id: Option<String>,
    pub created_at: String,
    pub boosts: Vec<BoostCount>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub messages: Vec<MessageItem>,
}

#[derive(sqlx::FromRow)]
struct MessageRow {
    id: String,
    room_id: String,
    author_name: String,
    body: String,
    attachment_blob_id: Option<String>,
    created_at: String,
}

#[derive(sqlx::FromRow)]
struct BoostRow {
    message_id: String,
    emoji: String,
    count: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(room_id): Path<String>,
    Query(params): Query<Params>,
) -> SlabResult<Json<Output>> {
    let session = ctx.auth.require_session(&jar).await?;
    let limit = params.limit.clamp(1, 200);

    let allowed: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM rooms r
         LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = ?
         WHERE r.id = ? AND (r.kind = 'open' OR m.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&room_id)
    .fetch_optional(ctx.db.pool())
    .await?;

    if allowed.is_none() {
        return Err(SlabError::forbidden("no access to this room"));
    }

    let mut rows: Vec<MessageRow> = sqlx::query_as(
        "SELECT id, room_id, author_name, body, attachment_blob_id, created_at
         FROM messages
         WHERE room_id = ?
         ORDER BY created_at DESC, id DESC
         LIMIT ?",
    )
    .bind(&room_id)
    .bind(limit)
    .fetch_all(ctx.db.pool())
    .await?;

    rows.reverse();

    let boost_rows: Vec<BoostRow> = sqlx::query_as(
        "SELECT b.message_id, b.emoji, COUNT(*) AS count
         FROM boosts b
         JOIN messages m ON m.id = b.message_id
         WHERE m.room_id = ?
         GROUP BY b.message_id, b.emoji
         ORDER BY b.emoji ASC",
    )
    .bind(&room_id)
    .fetch_all(ctx.db.pool())
    .await?;

    let mut boost_map: HashMap<String, Vec<BoostCount>> = HashMap::new();
    for br in boost_rows {
        boost_map
            .entry(br.message_id)
            .or_default()
            .push(BoostCount {
                emoji: br.emoji,
                count: br.count,
            });
    }

    let messages = rows
        .into_iter()
        .map(|r| {
            let boosts = boost_map.remove(&r.id).unwrap_or_default();
            MessageItem {
                id: r.id,
                room_id: r.room_id,
                author_name: r.author_name,
                body: r.body,
                attachment_blob_id: r.attachment_blob_id,
                created_at: r.created_at,
                boosts,
            }
        })
        .collect();

    Ok(Json(Output { messages }))
}
