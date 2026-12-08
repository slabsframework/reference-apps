use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{
    load_current_organization, settings_id_for_org, STATUS_SUMMARY_CACHE_KEY,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/settings", handle)
        .name("settings.update_settings")
        .summary("Update public status page branding settings")
}

#[derive(Debug, Deserialize)]
pub struct UpdateSettingsInput {
    pub site_name: String,
    pub tagline: String,
}

#[derive(Debug, Serialize)]
struct UpdateSettingsOutput {
    site_name: String,
    tagline: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<UpdateSettingsInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can update site branding.",
        ));
    }
    ctx.rate_limit
        .check_in("settings_update", &org.id, 20, 300)?;

    let site_name = input.site_name.trim().to_string();
    let tagline = input.tagline.trim().to_string();

    let mut v = Validate::new();
    v.required("site_name", &site_name)
        .min_len("site_name", &site_name, 2)
        .max_len("site_name", &site_name, 80)
        .required("tagline", &tagline)
        .max_len("tagline", &tagline, 200);
    v.finish()?;

    let settings_id = settings_id_for_org(&org.id);
    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;
    sqlx::query(
        "INSERT INTO settings (id, site_name, tagline, updated_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET
           site_name = excluded.site_name,
           tagline = excluded.tagline,
           updated_at = excluded.updated_at",
    )
    .bind(settings_id)
    .bind(&site_name)
    .bind(&tagline)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "settings.updated",
            "settings",
            settings_id,
            &json!({
                "organization_id": org.id,
                "site_name": site_name,
                "tagline": tagline,
            }),
        )
        .await?;

    tx.commit().await?;

    if let Err(err) = ctx
        .scoped(&org.id)
        .cache
        .delete(STATUS_SUMMARY_CACHE_KEY)
        .await
    {
        tracing::warn!(error = %err, "failed to invalidate status summary cache");
    }

    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(UpdateSettingsOutput { site_name, tagline }),
        )
            .into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::organizations::show_organization(),
        &Flash::success("Branding settings saved."),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn only_organization_admin_updates_branding() {
        let app = crate::test_app().await;

        app.ctx
            .scoped(crate::discovered_slabs::_organizations::DEFAULT_ORGANIZATION_ID)
            .cache
            .set(super::STATUS_SUMMARY_CACHE_KEY, "stale", 300)
            .await
            .unwrap();

        let member_cookie = app.acting_as("usr_member", "member").await;
        app.post_plain_form_with_cookie(
            "/settings",
            &member_cookie,
            "site_name=Member+Status&tagline=Should+fail",
        )
        .await
        .assert_forbidden();

        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        app.post_plain_form_with_cookie(
            "/settings",
            &admin_cookie,
            "site_name=Acme+Status&tagline=All+systems+monitored",
        )
        .await
        .assert_redirect("/organization");

        let (site_name, tagline): (String, String) =
            sqlx::query_as("SELECT site_name, tagline FROM settings WHERE id = 'default'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(site_name, "Acme Status");
        assert_eq!(tagline, "All systems monitored");

        let cached = app
            .ctx
            .scoped(crate::discovered_slabs::_organizations::DEFAULT_ORGANIZATION_ID)
            .cache
            .get(super::STATUS_SUMMARY_CACHE_KEY)
            .await
            .unwrap();
        assert!(cached.is_none());

        let audits = app.audit_entries(10).await;
        assert!(audits.iter().any(|a| a.action == "settings.updated"));
    }

    #[tokio::test]
    async fn new_organization_branding_edit_does_not_overwrite_default_probes_branding() {
        let app = crate::test_app().await;
        let signup = app
            .post_form(
                "/signup",
                "name=Nora+Ops&email=nora@example.com&password=strong-password-1",
            )
            .await;
        signup.assert_redirect("/dashboard");
        let nora_cookie = signup.session_cookie().expect("session cookie");

        app.post_plain_form_with_cookie(
            "/settings",
            &nora_cookie,
            "site_name=Northstar+Status&tagline=Northstar+uptime",
        )
        .await
        .assert_redirect("/organization");

        let (default_site_name,): (String,) =
            sqlx::query_as("SELECT site_name FROM settings WHERE id = 'default'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(default_site_name, "Beacon Probes");

        app.get_with_cookie("/organization", &nora_cookie)
            .await
            .assert_ok()
            .assert_contains("Northstar Status")
            .assert_contains("Northstar uptime");
    }
}
