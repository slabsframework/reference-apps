use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/boards/{board_id}/columns", handle)
        .name("boards.create_column")
        .summary("Add a workflow column to a Kanban board")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub name: String,
    #[serde(default = "default_color")]
    pub color: String,
}

fn default_color() -> String {
    "#3b82f6".to_string()
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Output {
    pub id: String,
    pub board_id: String,
    pub name: String,
    pub color: String,
    pub position: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(board_id): Path<String>,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let name = input.name.trim();
    if name.is_empty() {
        return Err(SlabError::validation("name", "column name cannot be empty"));
    }

    let mut tx = ctx.db.begin().await?;
    let board: Option<(String,)> = sqlx::query_as(
        "SELECT b.account_id
         FROM boards b
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = ?
         WHERE b.id = ? AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&board_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id,)) = board else {
        return Err(SlabError::forbidden("board not found or no access"));
    };

    let (next_pos,): (i64,) =
        sqlx::query_as("SELECT COALESCE(MAX(position) + 1, 0) FROM columns WHERE board_id = ?")
            .bind(&board_id)
            .fetch_one(&mut *tx)
            .await?;

    let col_id = id::new("col");
    sqlx::query(
        "INSERT INTO columns (id, account_id, board_id, name, color, position)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&col_id)
    .bind(&account_id)
    .bind(&board_id)
    .bind(name)
    .bind(input.color.trim())
    .bind(next_pos)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(Output {
            id: col_id,
            board_id,
            name: name.to_string(),
            color: input.color,
            position: next_pos,
        }),
    ))
}
