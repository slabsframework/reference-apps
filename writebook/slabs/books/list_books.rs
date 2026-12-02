use axum::{extract::State, http::HeaderMap, Json};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/books", handle)
        .name("books.list_books")
        .summary("List books visible to the caller (published for guests, everyone_access + accesses for members, all for admins)")
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct BookItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub author: String,
    pub slug: String,
    pub theme: String,
    pub published: bool,
    pub everyone_access: bool,
    pub cover_blob_id: Option<String>,
    pub leaf_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub books: Vec<BookItem>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.optional_auth(&jar, &headers).await?;

    let books: Vec<BookItem> = match principal {
        Some(p) if p.role == "admin" => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme,
                        (b.published != 0) AS published,
                        (b.everyone_access != 0) AS everyone_access,
                        b.cover_blob_id,
                        (SELECT COUNT(*) FROM leaves l WHERE l.book_id = b.id AND l.status = 'active') AS leaf_count,
                        b.created_at, b.updated_at
                 FROM books b
                 ORDER BY b.updated_at DESC, b.id DESC",
            )
            .fetch_all(ctx.db.reader())
            .await?
        }
        Some(p) => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme,
                        (b.published != 0) AS published,
                        (b.everyone_access != 0) AS everyone_access,
                        b.cover_blob_id,
                        (SELECT COUNT(*) FROM leaves l WHERE l.book_id = b.id AND l.status = 'active') AS leaf_count,
                        b.created_at, b.updated_at
                 FROM books b
                 WHERE b.published = 1
                    OR b.everyone_access = 1
                    OR EXISTS (
                        SELECT 1 FROM accesses a
                        WHERE a.book_id = b.id AND a.user_id = ?
                    )
                 ORDER BY b.updated_at DESC, b.id DESC",
            )
            .bind(&p.user_id)
            .fetch_all(ctx.db.reader())
            .await?
        }
        None => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme,
                        (b.published != 0) AS published,
                        (b.everyone_access != 0) AS everyone_access,
                        b.cover_blob_id,
                        (SELECT COUNT(*) FROM leaves l WHERE l.book_id = b.id AND l.status = 'active') AS leaf_count,
                        b.created_at, b.updated_at
                 FROM books b
                 WHERE b.published = 1
                 ORDER BY b.updated_at DESC, b.id DESC",
            )
            .fetch_all(ctx.db.reader())
            .await?
        }
    };

    Ok(Json(Output { books }))
}
