use axum::{
    body::Bytes,
    extract::{Multipart, State},
    http::HeaderMap,
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

const MAX_PHOTO_BYTES: usize = 5 * 1024 * 1024;
/// Twice the largest display size, so photos stay sharp on high-density screens.
const PHOTO_PIXELS: u32 = 256;

pub fn slab() -> SlabDef {
    SlabDef::post("/account/avatar", handle)
        .name("account.upload_avatar")
        .summary("Upload the signed-in teammate's photo, resized to a 256x256 PNG")
        .max_body_bytes(MAX_PHOTO_BYTES + 256 * 1024)
}

fn back_with_error(ctx: &AppCtx, headers: &HeaderMap, jar: CookieJar, message: &str) -> Response {
    htmx::flash_redirect(
        &ctx.auth,
        headers,
        jar,
        crate::routes::account::show_account(),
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
        .check_in("avatar_upload", &session.user_id, 10, 600)?;

    let mut filename = String::from("avatar.png");
    let mut payload: Option<Bytes> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| SlabError::bad_request(format!("Invalid multipart upload: {e}")))?
    {
        if field.name() == Some("avatar") {
            if let Some(name) = field.file_name().map(str::trim).filter(|n| !n.is_empty()) {
                filename = name.to_string();
            }
            let bytes = field
                .bytes()
                .await
                .map_err(|e| SlabError::bad_request(format!("Could not read photo: {e}")))?;
            if bytes.len() > MAX_PHOTO_BYTES {
                return Ok(back_with_error(
                    &ctx,
                    &headers,
                    jar,
                    "Choose a photo of 5 MB or less.",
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
            "Choose a PNG, JPEG, WebP, or GIF photo first.",
        ));
    };

    let stored = match ctx
        .storage
        .put_resized_image(&filename, bytes, PHOTO_PIXELS, PHOTO_PIXELS)
        .await
    {
        Ok(stored) => stored,
        Err(err) => {
            tracing::info!(error = %err, "rejected avatar upload");
            return Ok(back_with_error(
                &ctx,
                &headers,
                jar,
                "That file isn't a photo Beacon can read. Choose a PNG, JPEG, WebP, or GIF.",
            ));
        }
    };

    let mut tx = ctx.db.begin().await?;
    let previous: Option<(Option<String>,)> =
        sqlx::query_as("SELECT avatar_blob_id FROM users WHERE id = ?")
            .bind(&session.user_id)
            .fetch_optional(&mut *tx)
            .await?;
    sqlx::query("UPDATE users SET avatar_blob_id = ? WHERE id = ?")
        .bind(&stored.id)
        .bind(&session.user_id)
        .execute(&mut *tx)
        .await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "profile.avatar_uploaded",
            "user",
            &session.user_id,
            &json!({ "blob_id": stored.id }),
        )
        .await?;
    tx.commit().await?;

    if let Some(old_id) = previous.and_then(|(id,)| id) {
        if old_id != stored.id {
            if let Err(err) = ctx.storage.delete(&old_id).await {
                tracing::warn!(error = %err, blob_id = %old_id, "failed to delete replaced avatar blob");
            }
        }
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::account::show_account(),
        &Flash::success("Photo updated."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60,
        0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x7a, 0x5e, 0xab, 0x3f, 0x00, 0x00, 0x00, 0x00,
        0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    fn upload(cookie: &str, bytes: &[u8]) -> Request<Body> {
        let mut body = b"--BOUND\r\nContent-Disposition: form-data; name=\"avatar\"; filename=\"me.png\"\r\nContent-Type: image/png\r\n\r\n".to_vec();
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n--BOUND--\r\n");
        Request::builder()
            .method(Method::POST)
            .uri("/account/avatar")
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=BOUND")
            .header(header::COOKIE, cookie)
            .header("sec-fetch-site", "same-origin")
            .body(Body::from(body))
            .unwrap()
    }

    #[tokio::test]
    async fn stores_the_photo_and_replaces_the_previous_one() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        app.request(upload(&cookie, PNG_1X1))
            .await
            .assert_redirect("/account");
        let (first,): (Option<String>,) =
            sqlx::query_as("SELECT avatar_blob_id FROM users WHERE id = 'usr_1'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let first = first.expect("photo saved");

        app.request(upload(&cookie, PNG_1X1))
            .await
            .assert_redirect("/account");
        let (second,): (Option<String>,) =
            sqlx::query_as("SELECT avatar_blob_id FROM users WHERE id = 'usr_1'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_ne!(second.as_deref(), Some(first.as_str()));
        assert!(app
            .ctx
            .storage
            .get_scoped_stream(&first, None)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn sends_unreadable_files_back_to_the_account_page() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        app.request(upload(&cookie, b"not really an image"))
            .await
            .assert_redirect("/account");
        let (photo,): (Option<String>,) =
            sqlx::query_as("SELECT avatar_blob_id FROM users WHERE id = 'usr_1'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(photo.is_none());
    }

    #[tokio::test]
    async fn requires_a_session() {
        let app = crate::test_app().await;
        let req = Request::builder()
            .method(Method::POST)
            .uri("/account/avatar")
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=BOUND")
            .body(Body::from("--BOUND--\r\n"))
            .unwrap();
        app.request(req).await.assert_unauthorized();
    }
}
