use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/rooms/{room_id}/join", handle)
        .name("rooms.join_room")
        .summary("Join an open room idempotently and invalidate room list cache")
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub room_id: String,
    pub user_id: String,
    pub joined: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(room_id): Path<String>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let session = ctx.auth.require_session(&jar).await?;

    let mut tx = ctx.db.begin().await?;

    let room: Option<(String,)> = sqlx::query_as(
        "SELECT r.kind
         FROM rooms r
         JOIN users u ON u.id = ?
         WHERE r.id = ? AND r.account_id = u.account_id",
    )
    .bind(&session.user_id)
    .bind(&room_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((kind,)) = room else {
        return Err(SlabError::not_found("room not found"));
    };

    if kind != "open" {
        return Err(SlabError::forbidden(
            "cannot self-join a closed or direct room",
        ));
    }

    let mem_id = id::new("mem");
    sqlx::query(
        "INSERT OR IGNORE INTO memberships (id, room_id, user_id, involvement)
         VALUES (?, ?, ?, 'everything')",
    )
    .bind(&mem_id)
    .bind(&room_id)
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    ctx.cache
        .delete(&format!("rooms:list:{}", session.user_id))
        .await?;

    Ok((
        StatusCode::OK,
        Json(Output {
            room_id,
            user_id: session.user_id,
            joined: true,
        }),
    ))
}
