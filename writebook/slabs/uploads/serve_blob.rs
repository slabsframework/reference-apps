use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Response,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/uploads/{blob_id}", handle)
        .name("uploads.serve_blob")
        .summary(
            "Serve a scoped blob from slabs-storage with safe response headers and book visibility enforcement",
        )
        .public()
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
         UNION ALL
         SELECT b.id AS book_id,
                (b.published != 0) AS published,
                (b.everyone_access != 0) AS everyone_access
         FROM leaves l
         JOIN books b ON b.id = l.book_id
         WHERE l.blob_id = ? AND l.status = 'active'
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
            return Err(SlabError::not_found("upload not found"));
        }
    } else {
        let is_admin = principal.as_ref().is_some_and(|p| p.role == "admin");
        if !is_admin {
            return Err(SlabError::not_found("upload not found"));
        }
        let is_trashed: Option<(String,)> = sqlx::query_as(
            "SELECT id FROM leaves WHERE blob_id = ? AND status != 'active' LIMIT 1",
        )
        .bind(&blob_id)
        .fetch_optional(ctx.db.reader())
        .await?;
        if is_trashed.is_some() {
            return Err(SlabError::not_found("upload not found"));
        }
    }

    let (meta, body) = ctx
        .storage
        .get_scoped_stream(&blob_id, Some("writebook_upload"))
        .await?
        .ok_or_else(|| SlabError::not_found("upload not found"))?;

    Ok(meta.into_safe_stream_response(body, true))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::{json, Value};

    #[tokio::test]
    async fn blocks_unlinked_bug_report_and_trashed_blobs_and_sets_safe_headers() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Blob Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let admin_cookie = setup.session_cookie().unwrap();
        let setup_body: Value = setup.json();
        let join_code = setup_body["join_code"].as_str().unwrap();

        let member_res = app
            .post_json(
                &format!("/api/join/{join_code}"),
                &json!({
                    "name": "Reader",
                    "email": "reader@example.com",
                    "password": "member-secret-password"
                }),
            )
            .await;
        let member_cookie = member_res.session_cookie().unwrap();

        // 1. Unlinked blob is 404 for guests and non-admin members
        let unlinked = app
            .ctx
            .storage
            .put_scoped(
                "writebook_upload",
                "orphan.png",
                Some("image/png"),
                b"\x89PNG\r\n\x1a\norphan",
            )
            .await
            .unwrap();
        assert_eq!(
            app.get(&format!("/uploads/{}", unlinked.id)).await.status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            app.get_with_cookie(&format!("/uploads/{}", unlinked.id), &member_cookie)
                .await
                .status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            app.get_with_cookie(&format!("/uploads/{}", unlinked.id), &admin_cookie)
                .await
                .status,
            StatusCode::OK
        );

        // 2. Framework bug_report scoped blob is isolated (404 even for admin)
        let bug_shot = app
            .ctx
            .storage
            .put_scoped(
                "bug_report",
                "screenshot.png",
                Some("image/png"),
                b"\x89PNG\r\n\x1a\nsecret-shot",
            )
            .await
            .unwrap();
        assert_eq!(
            app.get_with_cookie(&format!("/uploads/{}", bug_shot.id), &admin_cookie)
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        // 3. Active picture leaf serves safely; once trashed, returns 404 to everyone
        let book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &admin_cookie,
                &json!({ "title": "Photo Book", "published": true }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();

        let boundary = "----ServeBlobBoundary";
        let mut mp = Vec::new();
        mp.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"photo.png\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        mp.extend_from_slice(b"\x89PNG\r\n\x1a\nphoto-bytes");
        mp.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let pic_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/books/{book_id}/pictures"))
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header(header::COOKIE, &admin_cookie)
            .body(Body::from(mp))
            .unwrap();
        let pic: Value = app.request(pic_req).await.json();
        let leaf_id = pic["id"].as_str().unwrap();
        let blob_id = pic["blob_id"].as_str().unwrap();

        let active_res = app.get(&format!("/uploads/{blob_id}")).await;
        assert_eq!(active_res.status, StatusCode::OK);
        assert_eq!(
            active_res
                .headers
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
        assert_eq!(
            active_res
                .headers
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|v| v.to_str().ok()),
            Some("default-src 'none'; sandbox")
        );

        let trash = app
            .delete_with_cookie(
                &format!("/api/books/{book_id}/leaves/{leaf_id}"),
                &admin_cookie,
            )
            .await;
        assert_eq!(trash.status, StatusCode::OK);

        assert_eq!(
            app.get(&format!("/uploads/{blob_id}")).await.status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            app.get_with_cookie(&format!("/uploads/{blob_id}"), &member_cookie)
                .await
                .status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            app.get_with_cookie(&format!("/uploads/{blob_id}"), &admin_cookie)
                .await
                .status,
            StatusCode::NOT_FOUND
        );
    }
}
