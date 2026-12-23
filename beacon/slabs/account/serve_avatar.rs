use axum::{
    extract::{Path, State},
    response::Response,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/avatars/{blob_id}", handle)
        .name("account.serve_avatar")
        .summary("Serve a teammate's current photo to signed-in teammates")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(blob_id): Path<String>,
) -> SlabResult<Response> {
    ctx.auth.require_session(&jar).await?;

    // Only a photo someone uses right now; replaced and removed blobs stay unreachable.
    let current: Option<(String,)> =
        sqlx::query_as("SELECT id FROM users WHERE avatar_blob_id = ? LIMIT 1")
            .bind(&blob_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    if current.is_none() {
        return Err(SlabError::not_found("Photo not found."));
    }

    let Some((meta, stream)) = ctx.storage.get_scoped_stream(&blob_id, None).await? else {
        return Err(SlabError::not_found("Photo not found."));
    };
    Ok(meta.into_safe_stream_response(stream, true))
}

#[cfg(test)]
mod tests {
    use axum::body::Bytes;

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60,
        0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x7a, 0x5e, 0xab, 0x3f, 0x00, 0x00, 0x00, 0x00,
        0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[tokio::test]
    async fn serves_current_photos_to_teammates_only() {
        let app = crate::test_app().await;
        let png = PNG_1X1;
        let photo = app
            .ctx
            .storage
            .put_resized_image("me.png", Bytes::from_static(png), 256, 256)
            .await
            .unwrap();
        let unused = app
            .ctx
            .storage
            .put_resized_image("old.png", Bytes::from_static(png), 256, 256)
            .await
            .unwrap();
        sqlx::query("UPDATE users SET avatar_blob_id = ? WHERE id = 'usr_1'")
            .bind(&photo.id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        let path = format!("/avatars/{}", photo.id);
        app.get(&path).await.assert_unauthorized();

        let cookie = app.acting_as("usr_1", "member").await;
        app.get_with_cookie(&path, &cookie)
            .await
            .assert_ok()
            .assert_header("content-type", "image/png")
            .assert_header("x-content-type-options", "nosniff");
        app.get_with_cookie(&format!("/avatars/{}", unused.id), &cookie)
            .await
            .assert_not_found();
    }
}
