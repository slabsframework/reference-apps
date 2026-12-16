use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/branding", handle)
        .name("settings.update_settings")
        .summary("Update the status page site name and tagline")
}

#[derive(Debug, Deserialize)]
struct UpdateBrandingInput {
    #[serde(default)]
    site_name: String,
    #[serde(default)]
    tagline: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<UpdateBrandingInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("settings_update", &session.user_id, 20, 300)?;

    let site_name = input.site_name.trim();
    let tagline = input.tagline.trim();
    let mut v = Validate::new();
    v.min_len("site_name", site_name, 2)
        .max_len("site_name", site_name, 80)
        .min_len("tagline", tagline, 1)
        .max_len("tagline", tagline, 200);
    if let Err(err) = v.finish() {
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::settings::show_settings(),
                &Flash::error("Enter a site name between 2 and 80 characters and a tagline."),
            ));
        }
        return Err(err);
    }

    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;
    sqlx::query(
        "INSERT INTO settings (id, site_name, tagline, updated_at) VALUES ('default', ?, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET site_name = excluded.site_name, tagline = excluded.tagline, updated_at = excluded.updated_at",
    )
    .bind(site_name)
    .bind(tagline)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "settings.branding_updated",
            "settings",
            "default",
            &json!({ "site_name": site_name }),
        )
        .await?;
    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success("Branding saved."),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn updates_site_name_and_tagline() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        app.post_plain_form_with_cookie(
            "/settings/branding",
            &cookie,
            "site_name=Proofwrite+Status&tagline=Live+checks+for+Proofwrite.",
        )
        .await
        .assert_redirect("/settings");

        let (name, tagline): (String, String) =
            sqlx::query_as("SELECT site_name, tagline FROM settings WHERE id = 'default'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(name, "Proofwrite Status");
        assert_eq!(tagline, "Live checks for Proofwrite.");
    }
}
