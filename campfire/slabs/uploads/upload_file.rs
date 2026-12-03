use axum::{
    extract::{Multipart, State},
    http::StatusCode,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;
use std::time::Duration;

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
    ctx.rate_limit.check_pair(
        &format!("upload:ip:{ip}"),
        20,
        &format!("upload:user:{}", session.user_id),
        20,
        60,
    )?;

    let (account_id,): (String,) = sqlx::query_as("SELECT account_id FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_one(ctx.db.pool())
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
            let bytes = field
                .bytes()
                .await
                .map_err(|e| SlabError::bad_request(format!("failed reading upload bytes: {e}")))?;

            if bytes.is_empty() {
                return Err(SlabError::validation(
                    "file",
                    "uploaded file cannot be empty",
                ));
            }

            let blob = ctx
                .storage
                .put_scoped(
                    "campfire_upload",
                    &filename,
                    content_type.as_deref(),
                    &bytes,
                )
                .await?;

            if let Err(err) = sqlx::query(
                "INSERT INTO upload_owners (blob_id, user_id, account_id) VALUES (?, ?, ?)",
            )
            .bind(&blob.id)
            .bind(&session.user_id)
            .bind(&account_id)
            .execute(ctx.db.pool())
            .await
            {
                let _ = ctx.storage.delete(&blob.id).await;
                return Err(err.into());
            }

            let token =
                ctx.auth
                    .sign_token("blob_download", &blob.id, Duration::from_secs(3600))?;
            let signed_url = format!("/uploads/{}?token={token}", blob.id);
            return Ok((StatusCode::CREATED, Json(Output { blob, signed_url })));
        }
    }

    Err(SlabError::validation(
        "file",
        "missing multipart field `file`",
    ))
}
