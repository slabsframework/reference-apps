use axum::{
    body::Bytes,
    extract::{Multipart, State},
    http::HeaderMap,
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY;

const MAX_LOGO_BYTES: usize = 5 * 1024 * 1024;

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/logo", handle)
        .name("settings.upload_logo")
        .summary("Upload and resize the status page brand logo to a 128x128 PNG")
        .max_body_bytes(MAX_LOGO_BYTES + 256 * 1024)
}

fn back_with_error(ctx: &AppCtx, headers: &HeaderMap, jar: CookieJar, message: &str) -> Response {
    htmx::flash_redirect(
        &ctx.auth,
        headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::error(message),
    )
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    mut multipart: Multipart,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("logo_upload", &session.user_id, 10, 600)?;

    let mut filename = String::from("logo.png");
    let mut payload: Option<Bytes> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| SlabError::bad_request(format!("Invalid multipart upload: {e}")))?
    {
        if field.name() == Some("logo") {
            if let Some(name) = field.file_name() {
                if !name.trim().is_empty() {
                    filename = name.trim().to_string();
                }
            }
            let bytes = field
                .bytes()
                .await
                .map_err(|e| SlabError::bad_request(format!("Could not read logo file: {e}")))?;
            if bytes.len() > MAX_LOGO_BYTES {
                return Ok(back_with_error(
                    &ctx,
                    &headers,
                    jar,
                    "Choose a logo of 5 MB or less.",
                ));
            }
            if !bytes.is_empty() {
                payload = Some(bytes);
            }
        }
    }

    let Some(bytes) = payload else {
        return Ok(back_with_error(
            &ctx,
            &headers,
            jar,
            "Choose a PNG, JPEG, WebP, or GIF image first.",
        ));
    };

    let stored = match ctx
        .storage
        .put_resized_image(&filename, bytes, 128, 128)
        .await
    {
        Ok(stored) => stored,
        Err(err) => {
            tracing::info!(error = %err, "rejected logo upload");
            return Ok(back_with_error(
                &ctx,
                &headers,
                jar,
                "That file isn't an image Beacon can read. Choose a PNG, JPEG, WebP, or GIF.",
            ));
        }
    };

    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;
    let previous_logo: Option<(Option<String>,)> =
        sqlx::query_as("SELECT logo_blob_id FROM settings WHERE id = 'default'")
            .fetch_optional(&mut *tx)
            .await?;

    sqlx::query("UPDATE settings SET logo_blob_id = ?, updated_at = ? WHERE id = 'default'")
        .bind(&stored.id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "settings.logo_uploaded",
            "settings",
            "default",
            &json!({ "blob_id": stored.id }),
        )
        .await?;
    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    if let Some(old_id) = previous_logo.and_then(|(id,)| id) {
        if old_id != stored.id {
            if let Err(err) = ctx.storage.delete(&old_id).await {
                tracing::warn!(error = %err, blob_id = %old_id, "failed to delete replaced logo blob");
            }
        }
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success("Logo updated."),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn sends_unreadable_files_back_to_settings() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let req = axum::http::Request::builder()
            .method(axum::http::Method::POST)
            .uri("/settings/logo")
            .header(
                axum::http::header::CONTENT_TYPE,
                "multipart/form-data; boundary=BOUND",
            )
            .header(axum::http::header::COOKIE, &cookie)
            .header("sec-fetch-site", "same-origin")
            .body(axum::body::Body::from(
                "--BOUND\r\nContent-Disposition: form-data; name=\"logo\"; filename=\"logo.png\"\r\nContent-Type: image/png\r\n\r\nnot an image\r\n--BOUND--\r\n",
            ))
            .unwrap();
        app.request(req).await.assert_redirect("/settings");
        let (logo,): (Option<String>,) =
            sqlx::query_as("SELECT logo_blob_id FROM settings WHERE id = 'default'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(logo.is_none());
    }

    #[tokio::test]
    async fn requires_authentication_for_logo_upload() {
        let app = crate::test_app().await;
        let req = axum::http::Request::builder()
            .method(axum::http::Method::POST)
            .uri("/settings/logo")
            .header(
                axum::http::header::CONTENT_TYPE,
                "multipart/form-data; boundary=BOUND",
            )
            .body(axum::body::Body::from("--BOUND--\r\n"))
            .unwrap();
        app.request(req).await.assert_unauthorized();
    }
}
