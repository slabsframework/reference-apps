use axum::{
    extract::{Multipart, State},
    http::StatusCode,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;
use std::time::Duration;

use crate::discovered_slabs::_limits::{
    ensure_upload_capacity, max_upload_storage_bytes, UPLOAD_SCOPE,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/api/uploads", handle)
        .name("uploads.upload_file")
        .summary(
            "Upload a scoped file attachment via multipart form into slabs-storage with ownership tracking and expiring signed URL",
        )
        .max_body_bytes(25 * 1024 * 1024)
}

#[derive(Debug, Serialize)]
pub struct Output {
    #[serde(flatten)]
    pub blob: BlobMeta,
    pub signed_url: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    mut multipart: Multipart,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit.check_in("upload_ip", &ip, 20, 60)?;
    ctx.rate_limit
        .check_in("upload_user", &session.user_id, 20, 60)?;

    ensure_upload_capacity(
        ctx.storage.scope_usage_bytes(UPLOAD_SCOPE).await?,
        max_upload_storage_bytes(),
    )?;

    let (account_id,): (String,) = sqlx::query_as("SELECT account_id FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_one(ctx.db.reader())
        .await?;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| SlabError::bad_request(format!("multipart error: {e}")))?
    {
        if field.name() == Some("file") {
            let filename = field
                .file_name()
                .map(ToString::to_string)
                .unwrap_or_else(|| "upload.bin".to_string());
            let content_type = field.content_type().map(ToString::to_string);

            let uploads = ctx.storage.scoped(UPLOAD_SCOPE);
            let blob = uploads
                .put_stream(&filename, content_type.as_deref(), field)
                .await?;

            if blob.byte_size == 0 {
                if let Err(cleanup_err) = uploads.delete(&blob.id).await {
                    tracing::warn!(
                        blob_id = %blob.id,
                        error = %cleanup_err,
                        "failed to clean up empty upload"
                    );
                }
                return Err(SlabError::validation(
                    "file",
                    "uploaded file cannot be empty",
                ));
            }

            if let Err(err) = sqlx::query(
                "INSERT INTO upload_owners (blob_id, user_id, account_id) VALUES (?, ?, ?)",
            )
            .bind(&blob.id)
            .bind(&session.user_id)
            .bind(&account_id)
            .execute(ctx.db.writer())
            .await
            {
                if let Err(cleanup_err) = uploads.delete(&blob.id).await {
                    tracing::warn!(
                        blob_id = %blob.id,
                        error = %cleanup_err,
                        "failed to clean up orphaned upload after DB error"
                    );
                }
                return Err(err.into());
            }

            let token =
                ctx.auth
                    .sign_token("blob_download", &blob.id, Duration::from_secs(3600))?;
            let signed_url = format!(
                "{}?token={token}",
                crate::routes::uploads::download_file(&blob.id)
            );
            return Ok((StatusCode::CREATED, Json(Output { blob, signed_url })));
        }
    }

    Err(SlabError::validation(
        "file",
        "missing multipart field `file`",
    ))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::{json, Value};

    fn multipart_request(
        cookie: Option<&str>,
        field_name: &str,
        filename: &str,
        bytes: &[u8],
    ) -> Request<Body> {
        let boundary = "----UploadTestBoundary";
        let mut payload = Vec::new();
        payload.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\nContent-Type: text/plain\r\n\r\n"
            )
            .as_bytes(),
        );
        payload.extend_from_slice(bytes);
        payload.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let mut builder = Request::builder()
            .method(Method::POST)
            .uri("/api/uploads")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header("sec-fetch-site", "same-origin");
        if let Some(c) = cookie {
            builder = builder.header(header::COOKIE, c);
        }
        builder.body(Body::from(payload)).unwrap()
    }

    #[tokio::test]
    async fn upload_file_requires_auth_validates_payload_and_returns_working_signed_url() {
        let app = crate::test_app().await;

        let anon = app
            .request(multipart_request(None, "file", "a.txt", b"hi"))
            .await;
        assert_eq!(anon.status, StatusCode::UNAUTHORIZED);

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Uploads HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();

        let empty = app
            .request(multipart_request(Some(&cookie), "file", "empty.txt", b""))
            .await;
        assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);

        let wrong_field = app
            .request(multipart_request(Some(&cookie), "other", "a.txt", b"hi"))
            .await;
        assert_eq!(wrong_field.status, StatusCode::UNPROCESSABLE_ENTITY);

        let ok = app
            .request(multipart_request(
                Some(&cookie),
                "file",
                "hello.txt",
                b"campfire bytes",
            ))
            .await;
        assert_eq!(ok.status, StatusCode::CREATED);
        let body: Value = ok.json();
        let blob_id = body["id"].as_str().unwrap();
        assert_eq!(body["filename"], "hello.txt");
        assert_eq!(body["byte_size"], 14);
        let signed_url = body["signed_url"].as_str().unwrap();
        assert!(signed_url.starts_with("/uploads/"));

        let (owner_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM upload_owners WHERE blob_id = ?")
                .bind(blob_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(owner_count, 1);

        let dl = app.get(signed_url).await;
        assert_eq!(dl.status, StatusCode::OK);
        assert_eq!(dl.text(), "campfire bytes");
    }
}
