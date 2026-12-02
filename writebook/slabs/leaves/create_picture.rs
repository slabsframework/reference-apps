use axum::{
    extract::{Multipart, Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use bytes::Bytes;
use chrono::Utc;
use serde::Serialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/books/{book_id}/pictures", handle)
        .name("leaves.create_picture")
        .summary("Upload an image via multipart form into slabs-storage and create a picture leaf")
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub book_id: String,
    pub kind: String,
    pub title: String,
    pub slug: String,
    pub caption: String,
    pub blob_id: String,
    pub image_url: String,
    pub content_type: String,
    pub byte_size: i64,
    pub position_score: f64,
    pub status: String,
    pub fingerprint: String,
    pub created_at: String,
    pub updated_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    mut multipart: Multipart,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

    let book_exists: Option<(String,)> = sqlx::query_as("SELECT id FROM books WHERE id = ?")
        .bind(&book_id)
        .fetch_optional(ctx.db.reader())
        .await?;
    if book_exists.is_none() {
        return Err(SlabError::not_found("book not found"));
    }

    let can_edit = if principal.role == "admin" {
        true
    } else {
        let level: Option<(String,)> = sqlx::query_as(
            "SELECT level FROM accesses WHERE book_id = ? AND user_id = ? AND level = 'editor'",
        )
        .bind(&book_id)
        .bind(&principal.user_id)
        .fetch_optional(ctx.db.reader())
        .await?;
        level.is_some()
    };

    if !can_edit {
        return Err(SlabError::forbidden("editor permission required"));
    }

    let mut title_opt: Option<String> = None;
    let mut caption = String::new();
    let mut file_data: Option<(String, Option<String>, Bytes)> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| SlabError::bad_request(format!("multipart error: {e}")))?
    {
        match field.name() {
            Some("title") => {
                let text = field
                    .text()
                    .await
                    .map_err(|e| SlabError::bad_request(format!("failed reading title: {e}")))?;
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    title_opt = Some(trimmed.to_string());
                }
            }
            Some("caption") => {
                caption = field
                    .text()
                    .await
                    .map_err(|e| SlabError::bad_request(format!("failed reading caption: {e}")))?
                    .trim()
                    .to_string();
            }
            Some("file" | "image") => {
                let filename = field
                    .file_name()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "picture.png".to_string());
                let content_type = field.content_type().map(ToString::to_string);
                let bytes = field.bytes().await.map_err(|e| {
                    SlabError::bad_request(format!("failed reading upload bytes: {e}"))
                })?;
                file_data = Some((filename, content_type, bytes));
            }
            _ => {}
        }
    }

    let Some((filename, content_type, bytes)) = file_data else {
        return Err(SlabError::validation(
            "file",
            "missing multipart field `file` or `image`",
        ));
    };

    if bytes.is_empty() {
        return Err(SlabError::validation(
            "file",
            "uploaded image cannot be empty",
        ));
    }

    let meta = ctx
        .storage
        .put(&filename, content_type.as_deref(), bytes)
        .await?;

    if !meta.content_type.starts_with("image/") {
        let _ = ctx.storage.delete(&meta.id).await;
        return Err(SlabError::validation(
            "file",
            "picture leaf must be an image/* upload",
        ));
    }

    let title = title_opt.unwrap_or_else(|| {
        meta.filename
            .rsplit_once('.')
            .map_or_else(|| meta.filename.clone(), |(stem, _)| stem.to_string())
    });
    let slug = slug::slugify(&title);
    let leaf_id = id::new("lef");
    let fp = fingerprint(&[&title, &caption, &meta.id]);
    let now = Utc::now().to_rfc3339();

    let mut tx = ctx.db.begin().await?;

    let (max_pos,): (Option<f64>,) = sqlx::query_as(
        "SELECT MAX(position_score) FROM leaves WHERE book_id = ? AND status = 'active'",
    )
    .bind(&book_id)
    .fetch_one(&mut *tx)
    .await?;

    let position_score = position::between(max_pos, None);

    sqlx::query(
        "INSERT INTO leaves
            (id, book_id, kind, title, slug, body, caption, blob_id, position_score, status, fingerprint, created_at, updated_at)
         VALUES (?, ?, 'picture', ?, ?, '', ?, ?, ?, 'active', ?, ?, ?)",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .bind(&title)
    .bind(&slug)
    .bind(&caption)
    .bind(&meta.id)
    .bind(position_score)
    .bind(&fp)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO edits (id, leaf_id, user_id, action, title_snapshot, body_snapshot, created_at)
         VALUES (?, ?, ?, 'create', ?, ?, ?)",
    )
    .bind(id::new("edt"))
    .bind(&leaf_id)
    .bind(&principal.user_id)
    .bind(&title)
    .bind(&caption)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO leaf_search_index (leaf_id, book_id, title, content)
         VALUES (?, ?, ?, ?)",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .bind(&title)
    .bind(&caption)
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
                "action": "picture_created"
            }),
        )
        .await?;

    tx.commit().await?;

    let image_url = format!("/uploads/{}", meta.id);

    Ok((
        StatusCode::CREATED,
        Json(Output {
            id: leaf_id,
            book_id,
            kind: "picture".to_string(),
            title,
            slug,
            caption,
            blob_id: meta.id,
            image_url,
            content_type: meta.content_type,
            byte_size: meta.byte_size,
            position_score,
            status: "active".to_string(),
            fingerprint: fp,
            created_at: now.clone(),
            updated_at: now,
        }),
    ))
}
