use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::patch("/api/cards/{card_id}/steps/{step_id}", handle)
        .name("cards.toggle_step")
        .summary("Update a checklist step's completion state or text")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub completed: Option<bool>,
    pub content: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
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
    Path((card_id, step_id)): Path<(String, String)>,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let mut tx = ctx.db.begin().await?;

    let existing: Option<Output> = sqlx::query_as(
        "SELECT s.id, s.card_id, s.content, s.completed, s.position
         FROM steps s
         JOIN cards c ON c.id = s.card_id
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE s.id = ? AND s.card_id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&step_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(mut step) = existing else {
        return Err(SlabError::not_found("step not found or no access"));
    };

    if let Some(done) = input.completed {
        step.completed = done;
    }
    if let Some(text) = input.content {
        let trimmed = text.trim();
        let mut v = Validate::new();
        v.required("content", trimmed)
            .max_len("content", trimmed, 500);
        v.finish()?;
        step.content = trimmed.to_string();
    }

    sqlx::query("UPDATE steps SET content = ?, completed = ? WHERE id = ?")
        .bind(&step.content)
        .bind(step.completed)
        .bind(&step.id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok((StatusCode::OK, Json(step)))
}
