use axum::{extract::State, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/rooms", handle)
        .name("rooms.list_rooms")
        .summary("List all rooms visible to the signed-in user (cached briefly via slabs-cache)")
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct RoomItem {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub is_member: bool,
    pub message_count: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Output {
    pub rooms: Vec<RoomItem>,
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Json<Output>> {
    let session = ctx.auth.require_session(&jar).await?;
    let cache_key = format!("rooms:list:{}", session.user_id);

    if let Some(cached) = ctx.cache.get_json::<Output>(&cache_key).await? {
        return Ok(Json(cached));
    }

    let rooms: Vec<RoomItem> = sqlx::query_as(
        "SELECT
            r.id,
            r.name,
            r.kind,
            (m.id IS NOT NULL) AS is_member,
            (SELECT COUNT(*) FROM messages msg WHERE msg.room_id = r.id) AS message_count,
            r.created_at
         FROM rooms r
         JOIN users u ON u.id = ?
         LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = u.id
         WHERE r.account_id = u.account_id
           AND (r.kind = 'open' OR m.id IS NOT NULL)
         ORDER BY r.created_at ASC",
    )
    .bind(&session.user_id)
    .fetch_all(ctx.db.pool())
    .await?;

    let output = Output { rooms };
    ctx.cache.set_json(&cache_key, &output, 30).await?;

    Ok(Json(output))
}
