use axum::{
    body::Bytes,
    extract::{Multipart, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::Brand;
use crate::discovered_slabs::_organizations::{
    delete_org_logo_blob, load_current_organization, settings_id_for_org, STATUS_SUMMARY_CACHE_KEY,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/logo", handle)
        .name("settings.upload_logo")
        .summary("Upload and resize the status page brand logo")
        .max_body_bytes(2 * 1024 * 1024)
}

#[derive(Debug, Serialize)]
struct UploadLogoOutput {
    logo_blob_id: String,
    content_type: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    mut multipart: Multipart,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can upload a brand logo.",
        ));
    }
    ctx.rate_limit
        .check_in("logo_upload_org", &org.id, 5, 600)?;
    ctx.rate_limit
        .check_in("logo_upload_user", &session.user_id, 5, 600)?;

    let mut logo_file: Option<(String, Bytes)> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| SlabError::bad_request(format!("invalid multipart payload: {e}")))?
    {
        if field.name() == Some("logo") {
            let filename = field
                .file_name()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("logo.png")
                .to_string();
            let bytes = field
                .bytes()
                .await
                .map_err(|e| SlabError::bad_request(format!("failed to read logo upload: {e}")))?;
            logo_file = Some((filename, bytes));
            break;
        }
    }

    let Some((filename, data)) = logo_file else {
        return Err(SlabError::validation("logo", "logo file is required"));
    };
    if data.is_empty() {
        return Err(SlabError::validation("logo", "logo file cannot be empty"));
    }

    let scoped = ctx.scoped(&org.id);
    let blob = scoped
        .storage
        .put_resized_image(&filename, data, 128, 128)
        .await?;

    let settings_id = settings_id_for_org(&org.id);
    let now = ctx.clock.now_rfc3339();
    let persist_result: SlabResult<Option<String>> = async {
        let mut tx = ctx.db.begin().await?;
        let previous_logo: Option<String> =
            sqlx::query_scalar("SELECT logo_blob_id FROM settings WHERE id = ?")
                .bind(settings_id)
                .fetch_optional(&mut *tx)
                .await?
                .flatten();

        sqlx::query(
            "INSERT INTO settings (id, site_name, tagline, logo_blob_id, updated_at)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
               logo_blob_id = excluded.logo_blob_id,
               updated_at = excluded.updated_at",
        )
        .bind(settings_id)
        .bind(&org.name)
        .bind(Brand::default().tagline)
        .bind(&blob.id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        ctx.audit
            .record_in_tx(
                &mut tx,
                Some(&session.user_id),
                "settings.logo_uploaded",
                "settings",
                settings_id,
                &json!({
                    "organization_id": org.id,
                    "blob_id": blob.id,
                    "filename": blob.filename,
                    "byte_size": blob.byte_size,
                }),
            )
            .await?;

        tx.commit().await?;
        Ok(previous_logo)
    }
    .await;

    let previous_logo = match persist_result {
        Ok(prev) => prev,
        Err(err) => {
            if let Err(cleanup_err) = ctx.storage.delete(&blob.id).await {
                tracing::warn!(
                    error = %cleanup_err,
                    blob_id = %blob.id,
                    "failed to delete orphaned logo blob after database error"
                );
            }
            return Err(err);
        }
    };

    if let Some(old_blob_id) = previous_logo.filter(|old| old != &blob.id) {
        if let Err(err) = delete_org_logo_blob(&ctx, &org.id, &old_blob_id).await {
            tracing::warn!(
                error = %err,
                blob_id = %old_blob_id,
                "failed to delete replaced organization brand logo blob"
            );
        }
    }

    if let Err(err) = scoped.cache.delete(STATUS_SUMMARY_CACHE_KEY).await {
        tracing::warn!(error = %err, "failed to invalidate status summary cache");
    }

    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(UploadLogoOutput {
                logo_blob_id: blob.id,
                content_type: blob.content_type,
            }),
        )
            .into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::organizations::show_organization(),
        &Flash::success("Brand logo updated."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };

    const VALID_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    fn multipart_logo_request(cookie: &str, png_bytes: &[u8]) -> Request<Body> {
        let boundary = "BEACONLOGOBOUNDARY";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"logo\"; filename=\"brand.png\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(png_bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        Request::builder()
            .method(Method::POST)
            .uri("/settings/logo")
            .header(header::COOKIE, cookie)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap()
    }

    #[tokio::test]
    async fn admin_uploads_logo_png_and_updates_settings() {
        let app = crate::test_app().await;

        let member_cookie = app.acting_as("usr_member", "member").await;
        app.request(multipart_logo_request(&member_cookie, VALID_1X1_PNG))
            .await
            .assert_forbidden();

        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        app.request(multipart_logo_request(&admin_cookie, VALID_1X1_PNG))
            .await
            .assert_redirect("/organization");

        let (logo_blob_id,): (Option<String>,) =
            sqlx::query_as("SELECT logo_blob_id FROM settings WHERE id = 'default'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let blob_id = logo_blob_id.expect("logo_blob_id should be set");

        let (meta, bytes) = app
            .ctx
            .scoped(crate::discovered_slabs::_organizations::DEFAULT_ORGANIZATION_ID)
            .storage
            .get(&blob_id)
            .await
            .unwrap()
            .expect("logo should be scoped to organization");
        assert_eq!(meta.content_type, "image/png");
        assert_eq!(
            meta.scope.as_deref(),
            Some(crate::discovered_slabs::_organizations::DEFAULT_ORGANIZATION_ID)
        );
        assert!(!bytes.is_empty());
        assert!(app
            .ctx
            .scoped("org_unrelated")
            .storage
            .get(&blob_id)
            .await
            .unwrap()
            .is_none());

        let audits = app.audit_entries(10).await;
        assert!(audits.iter().any(|a| a.action == "settings.logo_uploaded"));

        // Uploading a second logo deletes the replaced blob from storage
        app.request(multipart_logo_request(&admin_cookie, VALID_1X1_PNG))
            .await
            .assert_redirect("/organization");
        let (next_blob_id,): (Option<String>,) =
            sqlx::query_as("SELECT logo_blob_id FROM settings WHERE id = 'default'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let next_blob_id = next_blob_id.expect("new logo_blob_id should be set");
        assert_ne!(next_blob_id, blob_id);
        assert!(app.ctx.storage.get(&blob_id).await.is_err());
        assert!(app.ctx.storage.get(&next_blob_id).await.is_ok());
    }
}
