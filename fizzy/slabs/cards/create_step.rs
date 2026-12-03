use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/cards/{card_id}/steps", handle)
        .name("cards.create_step")
        .summary("Add a checklist step to a card, replacing Fizzy Card::Multistep")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub content: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub card_id: String,
    pub content: String,
    pub completed: bool,
    pub position: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let content = input.content.trim();
    let mut v = Validate::new();
    v.required("content", content)
        .max_len("content", content, 500);
    v.finish()?;

    let mut tx = ctx.db.begin().await?;
    let card: Option<(String,)> = sqlx::query_as(
        "SELECT c.account_id
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id,)) = card else {
        return Err(SlabError::not_found("card not found or no access"));
    };

    let (position,): (i64,) =
        sqlx::query_as("SELECT COALESCE(MAX(position) + 1, 0) FROM steps WHERE card_id = ?")
            .bind(&card_id)
            .fetch_one(&mut *tx)
            .await?;

    let step_id = id::new("stp");
    sqlx::query(
        "INSERT INTO steps (id, account_id, card_id, content, completed, position)
         VALUES (?, ?, ?, ?, 0, ?)",
    )
    .bind(&step_id)
    .bind(&account_id)
    .bind(&card_id)
    .bind(content)
    .bind(position)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(Output {
            id: step_id,
            card_id,
            content: content.to_string(),
            completed: false,
            position,
        }),
    ))
}
