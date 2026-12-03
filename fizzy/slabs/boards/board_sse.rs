use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::IntoResponse,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/boards/{board_id}/events", handle)
        .name("boards.board_sse")
        .summary("Server-Sent Events live stream for card updates on a board")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(board_id): Path<String>,
) -> SlabResult<impl IntoResponse> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;

    let allowed: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&board_id)
    .fetch_optional(ctx.db.pool())
    .await?;

    if allowed.is_none() {
        return Err(SlabError::forbidden("no access to this board"));
    }

    Ok(ctx.realtime.sse_stream(&format!("board:{board_id}")))
}
