use axum::{
    extract::{Path, State},
    response::IntoResponse,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/rooms/{room_id}/events", handle)
        .name("realtime.room_sse")
        .summary("Server-Sent Events (SSE) live stream for messages and boosts in a room")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(room_id): Path<String>,
) -> SlabResult<impl IntoResponse> {
    let session = ctx.auth.require_session(&jar).await?;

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

    Ok(ctx.realtime.sse_stream(&format!("room:{room_id}")))
}
