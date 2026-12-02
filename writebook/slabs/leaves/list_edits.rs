use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/books/{book_id}/leaves/{leaf_id}/edits", handle)
        .name("leaves.list_edits")
        .summary("List revision history snapshots for a leaf")
}

#[derive(sqlx::FromRow)]
struct BookVisibility {
    published: bool,
    everyone_access: bool,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EditRow {
    pub id: String,
    pub leaf_id: String,
    pub user_id: Option<String>,
    pub editor_name: Option<String>,
    pub action: String,
    pub title_snapshot: String,
    pub body_snapshot: String,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub leaf_id: String,
    pub edits: Vec<EditRow>,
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

    let leaf_exists: Option<(String,)> =
        sqlx::query_as("SELECT id FROM leaves WHERE id = ? AND book_id = ?")
            .bind(&leaf_id)
            .bind(&book_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    if leaf_exists.is_none() {
        return Err(SlabError::not_found("leaf not found"));
    }

    let edits: Vec<EditRow> = sqlx::query_as(
        "SELECT e.id, e.leaf_id, e.user_id, u.name AS editor_name,
                e.action, e.title_snapshot, e.body_snapshot, e.created_at
         FROM edits e
         LEFT JOIN users u ON u.id = e.user_id
         WHERE e.leaf_id = ?
         ORDER BY e.created_at DESC, e.id DESC",
    )
    .bind(&leaf_id)
    .fetch_all(ctx.db.reader())
    .await?;

    Ok(Json(Output { leaf_id, edits }))
}
