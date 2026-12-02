use axum::{
    extract::{Path, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/uploads/{blob_id}", handle)
        .name("uploads.download_file")
        .summary("Serve a stored blob with its recorded Content-Type and safe filename")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(blob_id): Path<String>,
) -> SlabResult<Response> {
    let _session = ctx.auth.require_session(&jar).await?;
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

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use bytes::Bytes;
    use serde_json::json;

    #[tokio::test]
    async fn storage_put_and_authenticated_download_roundtrip() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Files",
                    "admin_name": "Sam",
                    "admin_handle": "sam",
                    "admin_email": "sam@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();

        let blob = app
            .ctx
            .storage
            .put(
                "notes.txt",
                Some("text/plain"),
                Bytes::from_static(b"hello slabs"),
            )
            .await
            .unwrap();

        let dl = app
            .get_with_cookie(&format!("/uploads/{}", blob.id), &cookie)
            .await;
        assert_eq!(dl.status, StatusCode::OK);
        assert_eq!(dl.text(), "hello slabs");
    }
}
