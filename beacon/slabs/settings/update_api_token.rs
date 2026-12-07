use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::flash_redirect_for;

pub fn slab() -> SlabDef {
    SlabDef::post("/account/tokens/{token_id}", handle)
        .name("settings.update_api_token")
        .summary("Rename one of the signed-in user's personal access tokens")
}

#[derive(Debug, Deserialize)]
pub struct UpdateTokenInput {
    pub description: String,
}

#[derive(Debug, Serialize)]
struct UpdateTokenOutput {
    id: String,
    description: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    Path(token_id): Path<String>,
    SlabForm(input): SlabForm<UpdateTokenInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check(&format!("token_update:{}", session.user_id), 30, 300)?;

    let description = input.description.trim().to_string();
    let mut v = Validate::new();
    v.required("description", &description)
        .max_len("description", &description, 120);
    v.finish()?;

    // Tokens belong to the user, not the active organization, so any of the
    // user's own active tokens can be renamed from any organization.
    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;
    let updated = sqlx::query(
        "UPDATE slabs_access_tokens SET description = ? \
         WHERE id = ? AND user_id = ? AND (expires_at IS NULL OR expires_at > ?)",
    )
    .bind(&description)
    .bind(&token_id)
    .bind(&session.user_id)
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(SlabError::not_found("Token not found."));
    }

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "user.token_renamed",
            "access_token",
            &token_id,
            &json!({ "description": description }),
        )
        .await?;
    tx.commit().await?;

    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(UpdateTokenOutput {
                id: token_id,
                description,
            }),
        )
            .into_response());
    }

    Ok(flash_redirect_for(
        &ctx,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success("Token renamed."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    async fn token_name(app: &slabs::test::TestApp, token_id: &str) -> String {
        let (name,): (String,) =
            sqlx::query_as("SELECT description FROM slabs_access_tokens WHERE id = ?")
                .bind(token_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        name
    }

    #[tokio::test]
    async fn owner_renames_a_token_and_other_users_cannot() {
        let app = crate::test_app().await;
        let (token_id, token) =
            crate::org_token(&app, "usr_member", "org_beacon", "CI token", "write").await;
        let path = format!("/account/tokens/{token_id}");

        app.post_plain_form(&path, "description=Nope")
            .await
            .assert_unauthorized();

        let other_cookie = app.acting_as("usr_admin", "admin").await;
        app.post_plain_form_with_cookie(&path, &other_cookie, "description=Hijacked")
            .await
            .assert_not_found();
        assert_eq!(token_name(&app, &token_id).await, "CI token");

        let cookie = app.acting_as("usr_member", "member").await;
        app.post_plain_form_with_cookie(&path, &cookie, "description=+")
            .await
            .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
        app.post_plain_form_with_cookie(
            &path,
            &cookie,
            &format!("description={}", "a".repeat(121)),
        )
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);

        app.post_plain_form_with_cookie(&path, &cookie, "description=+Nightly+deploys+")
            .await
            .assert_redirect("/account");
        assert_eq!(token_name(&app, &token_id).await, "Nightly deploys");

        // The renamed token still authenticates.
        app.get_with_bearer("/monitors", &token).await.assert_ok();

        app.get_with_cookie("/account", &cookie)
            .await
            .assert_ok()
            .assert_contains("Nightly deploys");

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "user.token_renamed" && a.target_id == token_id));
    }

    #[tokio::test]
    async fn expired_tokens_cannot_be_renamed() {
        let app = crate::test_app().await;
        let issued = app
            .ctx
            .auth
            .issue_access_token_with_expiry("usr_member", "member", "Short", "read", Some(1))
            .await
            .unwrap();
        app.advance_time(std::time::Duration::from_secs(25 * 3600));
        let cookie = app.acting_as("usr_member", "member").await;
        app.post_plain_form_with_cookie(
            &format!("/account/tokens/{}", issued.id),
            &cookie,
            "description=Renamed",
        )
        .await
        .assert_not_found();
    }
}
