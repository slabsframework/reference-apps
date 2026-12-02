use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/books/{book_id}/leaves/{leaf_id}", handle)
        .name("leaves.show_leaf")
        .summary("Show a leaf with safe rendered Markdown HTML, prev/next leaf IDs, and edit count")
}

#[derive(sqlx::FromRow)]
struct BookVisibility {
    published: bool,
    everyone_access: bool,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct LeafDetail {
    pub id: String,
    pub book_id: String,
    pub kind: String,
    pub title: String,
    pub slug: String,
    pub body: String,
    pub caption: String,
    pub blob_id: Option<String>,
    pub section_theme: Option<String>,
    pub position_score: f64,
    pub status: String,
    pub fingerprint: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub leaf: LeafDetail,
    pub rendered_html: String,
    pub prev_leaf_id: Option<String>,
    pub next_leaf_id: Option<String>,
    pub edit_count: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path((book_id, leaf_id)): Path<(String, String)>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.optional_auth(&jar, &headers).await?;

    let book: BookVisibility = sqlx::query_as(
        "SELECT (published != 0) AS published, (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("book not found"))?;

    let can_read = match &principal {
        Some(p) if p.role == "admin" => true,
        Some(_) if book.published || book.everyone_access => true,
        Some(p) => {
            let access: Option<(String,)> =
                sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                    .bind(&book_id)
                    .bind(&p.user_id)
                    .fetch_optional(ctx.db.reader())
                    .await?;
            access.is_some()
        }
        None => book.published,
    };

    if !can_read {
        return Err(SlabError::forbidden("you do not have access to this book"));
    }

    let leaf: LeafDetail = sqlx::query_as(
        "SELECT id, book_id, kind, title, slug, body, caption, blob_id, section_theme,
                position_score, status, fingerprint, created_at, updated_at
         FROM leaves
         WHERE id = ? AND book_id = ? AND status = 'active'",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("leaf not found"))?;

    let ordered_ids: Vec<(String,)> = sqlx::query_as(
        "SELECT id FROM leaves
         WHERE book_id = ? AND status = 'active'
         ORDER BY position_score ASC, id ASC",
    )
    .bind(&book_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let idx = ordered_ids.iter().position(|(id,)| id == &leaf_id);
    let prev_leaf_id = idx
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| ordered_ids.get(i))
        .map(|(id,)| id.clone());
    let next_leaf_id = idx
        .and_then(|i| ordered_ids.get(i + 1))
        .map(|(id,)| id.clone());

    let (edit_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM edits WHERE leaf_id = ?")
        .bind(&leaf_id)
        .fetch_one(ctx.db.reader())
        .await?;

    let rendered_html = html::render_markdown(&leaf.body).into_string();

    Ok(Json(Output {
        leaf,
        rendered_html,
        prev_leaf_id,
        next_leaf_id,
        edit_count,
    }))
}
