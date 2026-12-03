use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use serde::Serialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::delete("/api/books/{book_id}/leaves/{leaf_id}", handle)
        .name("leaves.trash_leaf")
        .summary("Soft-trash a leaf, remove it from FTS5 search, and record an edit snapshot")
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub book_id: String,
    pub status: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path((book_id, leaf_id)): Path<(String, String)>,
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

    let leaf: Option<(String, String)> = sqlx::query_as(
        "SELECT title, body FROM leaves
         WHERE id = ? AND book_id = ? AND status = 'active'",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((title, body)) = leaf else {
        return Err(SlabError::not_found("leaf not found"));
    };

    let now = Utc::now().to_rfc3339();

    sqlx::query("UPDATE leaves SET status = 'trashed', updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&leaf_id)
        .execute(&mut *tx)
        .await?;

    sqlx::query("DELETE FROM leaf_search_index WHERE leaf_id = ?")
        .bind(&leaf_id)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "INSERT INTO edits (id, leaf_id, user_id, action, title_snapshot, body_snapshot, created_at)
         VALUES (?, ?, ?, 'trash', ?, ?, ?)",
    )
    .bind(id::new("edt"))
    .bind(&leaf_id)
    .bind(&principal.user_id)
    .bind(&title)
    .bind(&body)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query("UPDATE books SET updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&book_id)
        .execute(&mut *tx)
        .await?;

    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "record_book_activity",
            json!({
                "book_id": book_id,
                "leaf_id": leaf_id,
                "action": "leaf_trashed"
            }),
        )
        .await?;

    tx.commit().await?;

    Ok(Json(Output {
        id: leaf_id,
        book_id,
        status: "trashed".to_string(),
    }))
}
