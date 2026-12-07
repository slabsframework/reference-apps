use axum::{
    extract::{Path, State},
    response::Response,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{
    load_optional_organization, settings_id_for_org, DEFAULT_ORGANIZATION_ID,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/brand/logo/{blob_id}", handle)
        .name("status.serve_logo")
        .summary("Serve the active site brand logo safely")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(blob_id): Path<String>,
) -> SlabResult<Response> {
    let default_active: Option<(Option<String>,)> =
        sqlx::query_as("SELECT logo_blob_id FROM settings WHERE id = 'default'")
            .fetch_optional(ctx.db.reader())
            .await?;

    let mut is_active_logo = default_active
        .and_then(|(logo_id,)| logo_id)
        .is_some_and(|active_id| active_id == blob_id);

    if !is_active_logo {
        let session = ctx.auth.optional_session(&jar).await?;
        if let Some(org) = load_optional_organization(&ctx, &jar, session.as_ref()).await {
            if org.id != DEFAULT_ORGANIZATION_ID {
                let org_active: Option<(Option<String>,)> =
                    sqlx::query_as("SELECT logo_blob_id FROM settings WHERE id = ?")
                        .bind(settings_id_for_org(&org.id))
                        .fetch_optional(ctx.db.reader())
                        .await?;
                is_active_logo = org_active
                    .and_then(|(logo_id,)| logo_id)
                    .is_some_and(|active_id| active_id == blob_id);
            }
        }
    }

    if !is_active_logo {
        return Err(SlabError::not_found("brand logo not found"));
    }

    let Some((meta, body)) = ctx.storage.get_scoped_stream(&blob_id, None).await? else {
        return Err(SlabError::not_found("brand logo not found"));
    };

    Ok(meta.into_safe_stream_response(body, true))
}

#[cfg(test)]
mod tests {
    use axum::{body::Bytes, http::header};

    // Valid 1x1 RGBA PNG generated with standard zlib CRC32 checksums.
    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60,
        0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x7a, 0x5e, 0xab, 0x3f, 0x00, 0x00, 0x00, 0x00,
        0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[tokio::test]
    async fn serves_only_active_resized_logo_png() {
        let app = crate::test_app().await;

        let logo = app
            .ctx
            .storage
            .put_resized_image("brand-mark.png", Bytes::from_static(PNG_1X1), 128, 128)
            .await
            .unwrap();
        let other = app
            .ctx
            .storage
            .put_resized_image("other.png", Bytes::from_static(PNG_1X1), 128, 128)
            .await
            .unwrap();

        sqlx::query("UPDATE settings SET logo_blob_id = ? WHERE id = 'default'")
            .bind(&logo.id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        let ok = app.get(&format!("/brand/logo/{}", logo.id)).await;
        ok.assert_ok()
            .assert_header("content-type", "image/png")
            .assert_header("x-content-type-options", "nosniff");
        let cd = ok
            .headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(cd.starts_with("inline;"));

        app.get(&format!("/brand/logo/{}", other.id))
            .await
            .assert_not_found();
    }
}
