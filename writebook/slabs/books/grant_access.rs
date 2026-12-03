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
    SlabDef::post("/api/books/{book_id}/accesses", handle)
        .name("books.grant_access")
        .summary("Grant reader or editor access to a user on a book")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub user_id: String,
    #[serde(default = "default_level")]
    pub level: String,
}

fn default_level() -> String {
    "reader".to_string()
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub book_id: String,
    pub user_id: String,
    pub level: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    Json(input): Json<Input>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

    let level = input.level.trim().to_lowercase();
    if !matches!(level.as_str(), "reader" | "editor") {
        return Err(SlabError::validation("level", "must be reader or editor"));
    }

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

    let (can_read, can_manage) = if principal.role == "admin" {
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
    if !can_manage {
        return Err(SlabError::forbidden("editor permission required"));
    }

    let user_exists: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE id = ?")
        .bind(&input.user_id)
        .fetch_optional(&mut *tx)
        .await?;
    if user_exists.is_none() {
        return Err(SlabError::not_found("user not found"));
    }

    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO accesses (user_id, book_id, level, created_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(user_id, book_id) DO UPDATE SET level = excluded.level",
    )
    .bind(&input.user_id)
    .bind(&book_id)
    .bind(&level)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(Json(Output {
        book_id,
        user_id: input.user_id,
        level,
    }))
}
