use axum::{
    extract::{Multipart, State},
    http::StatusCode,
    Json,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/uploads", handle)
        .name("uploads.upload_file")
        .summary(
            "Upload a file attachment via multipart form into slabs-storage with SHA-256 checksum",
        )
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    mut multipart: Multipart,
) -> SlabResult<(StatusCode, Json<BlobMeta>)> {
    let _session = ctx.auth.require_session(&jar).await?;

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

            let meta = ctx
                .storage
                .put(&filename, content_type.as_deref(), bytes)
                .await?;
            return Ok((StatusCode::CREATED, Json(meta)));
        }
    }

    Err(SlabError::validation(
        "file",
        "missing multipart field `file`",
    ))
}
