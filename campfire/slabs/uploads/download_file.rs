use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/uploads/{blob_id}", handle)
        .name("uploads.download_file")
        .summary(
            "Serve a stored blob via authenticated session or purpose-bound expiring signed token",
        )
}

#[derive(Debug, Deserialize)]
pub struct QueryParams {
    pub token: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(blob_id): Path<String>,
    Query(params): Query<QueryParams>,
) -> SlabResult<Response> {
    if let Some(token) = params.token.as_deref() {
        let signed_blob_id: String = ctx.auth.verify_token("blob_download", token)?;
        if signed_blob_id != blob_id {
            return Err(SlabError::unauthorized(
                "signed token does not match requested blob",
            ));
        }
    } else {
        let _session = ctx.auth.require_session(&jar).await?;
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

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use bytes::Bytes;
    use serde_json::json;
    use std::time::Duration;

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

        // Signed expiring token allows download without a session cookie
        let token = app
            .ctx
            .auth
            .sign_token("blob_download", &blob.id, Duration::from_secs(3600))
            .unwrap();
        let signed_dl = app
            .get(&format!("/uploads/{}?token={token}", blob.id))
            .await;
        assert_eq!(signed_dl.status, StatusCode::OK);
        assert_eq!(signed_dl.text(), "hello slabs");

        // Wrong-purpose or tampered token is rejected with 401
        let wrong_purpose = app
            .ctx
            .auth
            .sign_token("other_purpose", &blob.id, Duration::from_secs(3600))
            .unwrap();
        let rejected = app
            .get(&format!("/uploads/{}?token={wrong_purpose}", blob.id))
            .await;
        assert_eq!(rejected.status, StatusCode::UNAUTHORIZED);
    }
}
