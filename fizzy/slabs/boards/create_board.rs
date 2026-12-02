use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/boards", handle)
        .name("boards.create_board")
        .summary("Create a new Kanban board and grant creator watching access in one transaction")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub name: String,
    #[serde(default = "default_all_access")]
    pub all_access: bool,
    pub auto_postpone_days: Option<i64>,
}

fn default_all_access() -> bool {
    true
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Output {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub all_access: bool,
    pub auto_postpone_days: Option<i64>,
    pub created_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let name = input.name.trim();
    if name.is_empty() {
        return Err(SlabError::validation("name", "board name cannot be empty"));
    }

    let mut tx = ctx.db.begin().await?;
    let (account_id,): (String,) = sqlx::query_as("SELECT account_id FROM users WHERE id = ?")
        .bind(&principal.user_id)
        .fetch_one(&mut *tx)
        .await?;

    let board_id = id::new("brd");
    sqlx::query(
        "INSERT INTO boards (id, account_id, creator_id, name, all_access, auto_postpone_days)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&board_id)
    .bind(&account_id)
    .bind(&principal.user_id)
    .bind(name)
    .bind(input.all_access)
    .bind(input.auto_postpone_days)
    .execute(&mut *tx)
    .await?;

    let access_id = id::new("acs");
    sqlx::query(
        "INSERT INTO accesses (id, account_id, board_id, user_id, involvement)
         VALUES (?, ?, ?, ?, 'watching')",
    )
    .bind(&access_id)
    .bind(&account_id)
    .bind(&board_id)
    .bind(&principal.user_id)
    .execute(&mut *tx)
    .await?;

    let board: Output = sqlx::query_as(
        "SELECT id, account_id, name, all_access, auto_postpone_days, created_at
         FROM boards WHERE id = ?",
    )
    .bind(&board_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(board)))
}
