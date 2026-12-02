use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/uploads/{blob_id}", handle)
        .name("uploads.serve_blob")
        .summary("Serve a stored blob from slabs-storage with Content-Type and book visibility enforcement")
}

#[derive(sqlx::FromRow)]
struct LinkedBook {
    book_id: String,
    published: bool,
    everyone_access: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(blob_id): Path<String>,
) -> SlabResult<Response> {
    let principal = ctx.auth.optional_auth(&jar, &headers).await?;

    let linked: Option<LinkedBook> = sqlx::query_as(
        "SELECT b.id AS book_id,
                (b.published != 0) AS published,
                (b.everyone_access != 0) AS everyone_access
         FROM books b
         WHERE b.cover_blob_id = ?
            OR EXISTS (
                SELECT 1 FROM leaves l
                WHERE l.book_id = b.id AND l.blob_id = ?
            )
         LIMIT 1",
    )
    .bind(&blob_id)
    .bind(&blob_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    if let Some(book) = linked {
        let can_read = match &principal {
            Some(p) if p.role == "admin" => true,
            Some(_) if book.published || book.everyone_access => true,
            Some(p) => {
                let access: Option<(String,)> =
                    sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                        .bind(&book.book_id)
                        .bind(&p.user_id)
                        .fetch_optional(ctx.db.reader())
                        .await?;
                access.is_some()
            }
            None => book.published,
        };

        if !can_read {
            return Err(SlabError::forbidden(
                "you do not have access to this upload",
            ));
        }
    } else if principal.is_none() {
        return Err(SlabError::unauthorized("authentication required"));
    }

    let (meta, bytes) = ctx.storage.get(&blob_id).await?;

    let ct = HeaderValue::from_str(&meta.content_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    let disp = HeaderValue::from_str(&format!(
        "inline; filename=\"{}\"",
        meta.filename.replace('"', "")
    ))
    .unwrap_or_else(|_| HeaderValue::from_static("inline"));

    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, ct),
            (header::CONTENT_DISPOSITION, disp),
        ],
        bytes,
    )
        .into_response())
}
