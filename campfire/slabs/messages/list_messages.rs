use axum::{
    extract::{Path, Query, State},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;
use std::collections::HashMap;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/rooms/{room_id}/messages", handle)
        .name("messages.list_messages")
        .summary(
            "List recent messages in a room with cursor pagination and aggregated emoji boosts",
        )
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
    pub next_cursor: Option<String>,
    pub has_more: bool,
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
    Query(page): Query<Pagination>,
) -> SlabResult<Json<Output>> {
    let session = ctx.auth.require_session(&jar).await?;
    let limit = usize::try_from(page.clamped_limit(50, 200)).unwrap_or(50);
    let fetch_limit = page.fetch_limit(50, 200);

    let allowed: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM rooms r
         JOIN users u ON u.id = ?
         LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = u.id
         WHERE r.id = ?
           AND r.account_id = u.account_id
           AND (r.kind = 'open' OR m.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&room_id)
    .fetch_optional(ctx.db.pool())
    .await?;

    if allowed.is_none() {
        return Err(SlabError::forbidden("no access to this room"));
    }

    let rows: Vec<MessageRow> = if let Some(cursor) = page.cursor.as_deref() {
        sqlx::query_as(
            "SELECT id, room_id, author_name, body, attachment_blob_id, created_at
             FROM messages
             WHERE room_id = ? AND id < ?
             ORDER BY id DESC
             LIMIT ?",
        )
        .bind(&room_id)
        .bind(cursor)
        .bind(fetch_limit)
        .fetch_all(ctx.db.pool())
        .await?
    } else {
        sqlx::query_as(
            "SELECT id, room_id, author_name, body, attachment_blob_id, created_at
             FROM messages
             WHERE room_id = ?
             ORDER BY id DESC
             LIMIT ?",
        )
        .bind(&room_id)
        .bind(fetch_limit)
        .fetch_all(ctx.db.pool())
        .await?
    };

    let mut cursor_page = CursorPage::from_rows(rows, limit, |r| r.id.clone());
    cursor_page.items.reverse();

    let boost_rows: Vec<BoostRow> = if cursor_page.items.is_empty() {
        Vec::new()
    } else {
        let mut qb: QueryBuilder<'_, sqlx::Sqlite> = QueryBuilder::new(
            "SELECT message_id, emoji, COUNT(*) AS count FROM boosts WHERE message_id IN (",
        );
        let mut separated = qb.separated(", ");
        for msg in &cursor_page.items {
            separated.push_bind(&msg.id);
        }
        separated.push_unseparated(") GROUP BY message_id, emoji ORDER BY emoji ASC");
        qb.build_query_as::<BoostRow>()
            .fetch_all(ctx.db.pool())
            .await?
    };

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

    let messages = cursor_page
        .items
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

    Ok(Json(Output {
        messages,
        next_cursor: cursor_page.next_cursor,
        has_more: cursor_page.has_more,
    }))
}
