use axum::{
    extract::{Multipart, Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use serde::Serialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/books/{book_id}/pictures", handle)
        .name("leaves.create_picture")
        .summary("Upload an image via multipart form into slabs-storage and create a picture leaf")
        .max_body_bytes(25 * 1024 * 1024)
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

async fn cleanup_blob(ctx: &AppCtx, blob_id: &str) {
    if let Err(err) = ctx.storage.delete(blob_id).await {
        tracing::warn!(blob_id, error = %err, "failed to clean up orphaned picture blob");
    }
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    mut multipart: Multipart,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    ctx.rate_limit.check_pair(
        &format!("upload_pic:ip:{ip}"),
        20,
        &format!("upload_pic:user:{}", principal.user_id),
        20,
        60,
    )?;

    let book: Option<(bool, bool)> = sqlx::query_as(
        "SELECT (published != 0) AS published, (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(ctx.db.reader())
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
                .fetch_optional(ctx.db.reader())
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

    let mut title_opt: Option<String> = None;
    let mut caption = String::new();
    let mut uploaded_meta: Option<BlobMeta> = None;

    while let Some(field) = match multipart.next_field().await {
        Ok(f) => f,
        Err(e) => {
            if let Some(meta) = uploaded_meta {
                cleanup_blob(&ctx, &meta.id).await;
            }
            return Err(SlabError::bad_request(format!("multipart error: {e}")));
        }
    } {
        match field.name() {
            Some("title") => {
                let text = match field.text().await {
                    Ok(t) => t,
                    Err(e) => {
                        if let Some(meta) = uploaded_meta {
                            cleanup_blob(&ctx, &meta.id).await;
                        }
                        return Err(SlabError::bad_request(format!("failed reading title: {e}")));
                    }
                };
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    title_opt = Some(trimmed.to_string());
                }
            }
            Some("caption") => {
                let text = match field.text().await {
                    Ok(t) => t,
                    Err(e) => {
                        if let Some(meta) = uploaded_meta {
                            cleanup_blob(&ctx, &meta.id).await;
                        }
                        return Err(SlabError::bad_request(format!(
                            "failed reading caption: {e}"
                        )));
                    }
                };
                caption = text.trim().to_string();
            }
            Some("file" | "image") => {
                if let Some(prev) = uploaded_meta.take() {
                    cleanup_blob(&ctx, &prev.id).await;
                }
                let filename = field
                    .file_name()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "picture.png".to_string());
                let declared_ct = field
                    .content_type()
                    .map(|s| {
                        s.split(';')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_ascii_lowercase()
                    })
                    .filter(|s| !s.is_empty());

                if let Some(ref ct) = declared_ct {
                    if !matches!(
                        ct.as_str(),
                        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
                    ) {
                        return Err(SlabError::validation(
                            "file",
                            "picture leaf must be a PNG, JPEG, WebP, or GIF image",
                        ));
                    }
                }

                let meta = ctx
                    .storage
                    .put_scoped_stream("writebook_upload", &filename, declared_ct.as_deref(), field)
                    .await?;

                if meta.byte_size == 0 {
                    cleanup_blob(&ctx, &meta.id).await;
                    return Err(SlabError::validation(
                        "file",
                        "uploaded image cannot be empty",
                    ));
                }

                let stored_ct = meta
                    .content_type
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if !matches!(
                    stored_ct.as_str(),
                    "image/png" | "image/jpeg" | "image/webp" | "image/gif"
                ) {
                    cleanup_blob(&ctx, &meta.id).await;
                    return Err(SlabError::validation(
                        "file",
                        "picture leaf must be a PNG, JPEG, WebP, or GIF image",
                    ));
                }

                uploaded_meta = Some(meta);
            }
            _ => {}
        }
    }

    let mut v = Validate::new();
    if let Some(ref t) = title_opt {
        v.max_len("title", t, 200);
    }
    v.max_len("caption", &caption, 2_000);
    if let Err(err) = v.finish() {
        if let Some(meta) = uploaded_meta {
            cleanup_blob(&ctx, &meta.id).await;
        }
        return Err(err);
    }

    let Some(meta) = uploaded_meta else {
        return Err(SlabError::validation(
            "file",
            "missing multipart field `file` or `image`",
        ));
    };

    let title = title_opt.unwrap_or_else(|| {
        meta.filename
            .rsplit_once('.')
            .map_or_else(|| meta.filename.clone(), |(stem, _)| stem.to_string())
    });
    let mut tv = Validate::new();
    tv.required("title", &title).max_len("title", &title, 200);
    if let Err(err) = tv.finish() {
        cleanup_blob(&ctx, &meta.id).await;
        return Err(err);
    }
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

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::{json, Value};

    #[tokio::test]
    async fn rejects_svg_uploads_with_or_without_content_type() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Picture Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Art Book", "published": true }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();

        let boundary = "----SvgRejectBoundary";
        let svg_payload =
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";

        // Explicit image/svg+xml content type rejected
        let body_with_ct = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"xss.svg\"\r\nContent-Type: image/svg+xml\r\n\r\n{svg_payload}\r\n--{boundary}--\r\n"
        );
        let req = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/books/{book_id}/pictures"))
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header(header::COOKIE, &cookie)
            .body(Body::from(body_with_ct))
            .unwrap();
        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

        // Missing content type on .svg filename (inferred via mime_guess) also rejected
        let body_no_ct = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"xss.svg\"\r\n\r\n{svg_payload}\r\n--{boundary}--\r\n"
        );
        let req2 = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/books/{book_id}/pictures"))
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header(header::COOKIE, &cookie)
            .body(Body::from(body_no_ct))
            .unwrap();
        let res2 = app.request(req2).await;
        assert_eq!(res2.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
}
