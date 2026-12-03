use axum::{extract::State, http::HeaderMap, Json};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/boards", handle)
        .name("boards.list_boards")
        .summary("List boards accessible to the signed-in user along with their columns")
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ColumnItem {
    pub id: String,
    pub board_id: String,
    pub name: String,
    pub color: String,
    pub position: i64,
}

#[derive(Debug, Serialize)]
pub struct BoardItem {
    pub id: String,
    pub name: String,
    pub all_access: bool,
    pub columns: Vec<ColumnItem>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub boards: Vec<BoardItem>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;

    let rows: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT b.id, b.name, b.all_access
         FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)
         ORDER BY b.created_at ASC",
    )
    .bind(&principal.user_id)
    .fetch_all(ctx.db.pool())
    .await?;

    let all_cols: Vec<ColumnItem> = sqlx::query_as(
        "SELECT c.id, c.board_id, c.name, c.color, c.position
         FROM columns c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)
         ORDER BY c.position ASC, c.created_at ASC",
    )
    .bind(&principal.user_id)
    .fetch_all(ctx.db.pool())
    .await?;

    let boards = rows
        .into_iter()
        .map(|(id, name, all_access)| {
            let columns = all_cols
                .iter()
                .filter(|c| c.board_id == id)
                .map(|c| ColumnItem {
                    id: c.id.clone(),
                    board_id: c.board_id.clone(),
                    name: c.name.clone(),
                    color: c.color.clone(),
                    position: c.position,
                })
                .collect();
            BoardItem {
                id,
                name,
                all_access,
                columns,
            }
        })
        .collect();

    Ok(Json(Output { boards }))
}
