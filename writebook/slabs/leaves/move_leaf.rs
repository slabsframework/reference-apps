use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/books/{book_id}/leaves/moves", handle)
        .name("leaves.move_leaf")
        .summary("Reorder a leaf in O(1) using fractional position::between(prev, next)")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub leaf_id: String,
    pub after_leaf_id: Option<String>,
    pub before_leaf_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub book_id: String,
    pub position_score: f64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    Json(input): Json<Input>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

    let mut tx = ctx.db.begin().await?;

    let book: Option<(bool, bool)> = sqlx::query_as(
        "SELECT (published != 0) AS published, (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((published, everyone_access)) = book else {
        return Err(SlabError::not_found("book not found"));
    };

    let (can_read, can_edit) = if principal.role == "admin" {
        (true, true)
    } else {
        let level: Option<(String,)> =
            sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                .bind(&book_id)
                .bind(&principal.user_id)
                .fetch_optional(&mut *tx)
                .await?;
        let read = published || everyone_access || level.is_some();
        let edit = level.as_ref().is_some_and(|(l,)| l == "editor");
        (read, edit)
    };

    if !can_read {
        return Err(SlabError::not_found("book not found"));
    }
    if !can_edit {
        return Err(SlabError::forbidden("editor permission required"));
    }

    let target_exists: Option<(String,)> =
        sqlx::query_as("SELECT id FROM leaves WHERE id = ? AND book_id = ? AND status = 'active'")
            .bind(&input.leaf_id)
            .bind(&book_id)
            .fetch_optional(&mut *tx)
            .await?;
    if target_exists.is_none() {
        return Err(SlabError::not_found("leaf not found"));
    }

    let others: Vec<(String, f64)> = sqlx::query_as(
        "SELECT id, position_score
         FROM leaves
         WHERE book_id = ? AND status = 'active' AND id != ?
         ORDER BY position_score ASC, id ASC",
    )
    .bind(&book_id)
    .bind(&input.leaf_id)
    .fetch_all(&mut *tx)
    .await?;

    let (prev_score, next_score) = match (&input.after_leaf_id, &input.before_leaf_id) {
        (Some(after_id), Some(before_id)) => {
            let prev = others
                .iter()
                .find(|(id, _)| id == after_id)
                .map(|(_, s)| *s)
                .ok_or_else(|| SlabError::not_found("after_leaf_id not found"))?;
            let next = others
                .iter()
                .find(|(id, _)| id == before_id)
                .map(|(_, s)| *s)
                .ok_or_else(|| SlabError::not_found("before_leaf_id not found"))?;
            (Some(prev), Some(next))
        }
        (Some(after_id), None) => {
            let idx = others
                .iter()
                .position(|(id, _)| id == after_id)
                .ok_or_else(|| SlabError::not_found("after_leaf_id not found"))?;
            let prev = others.get(idx).map(|(_, s)| *s);
            let next = others.get(idx + 1).map(|(_, s)| *s);
            (prev, next)
        }
        (None, Some(before_id)) => {
            let idx = others
                .iter()
                .position(|(id, _)| id == before_id)
                .ok_or_else(|| SlabError::not_found("before_leaf_id not found"))?;
            let prev = idx
                .checked_sub(1)
                .and_then(|i| others.get(i))
                .map(|(_, s)| *s);
            let next = others.get(idx).map(|(_, s)| *s);
            (prev, next)
        }
        (None, None) => {
            let next = others.first().map(|(_, s)| *s);
            (None, next)
        }
    };

    let new_score = position::between(prev_score, next_score);
    let now = Utc::now().to_rfc3339();

    sqlx::query("UPDATE leaves SET position_score = ?, updated_at = ? WHERE id = ?")
        .bind(new_score)
        .bind(&now)
        .bind(&input.leaf_id)
        .execute(&mut *tx)
        .await?;

    sqlx::query("UPDATE books SET updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&book_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    Ok(Json(Output {
        id: input.leaf_id,
        book_id,
        position_score: new_score,
    }))
}
