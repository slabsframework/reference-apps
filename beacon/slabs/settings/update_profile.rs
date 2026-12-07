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

use crate::discovered_slabs::_layout::flash_redirect_for;

pub fn slab() -> SlabDef {
    SlabDef::post("/account/profile", handle)
        .name("settings.update_profile")
        .summary("Update the signed-in user's display name")
}

#[derive(Debug, Deserialize)]
pub struct UpdateProfileInput {
    pub name: String,
}

#[derive(Debug, Serialize)]
struct UpdateProfileOutput {
    name: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<UpdateProfileInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check(&format!("profile_update:{}", session.user_id), 30, 300)?;

    let name = input.name.trim().to_string();
    let mut v = Validate::new();
    v.required("name", &name)
        .min_len("name", &name, 2)
        .max_len("name", &name, 100);
    v.finish()?;

    let mut tx = ctx.db.begin().await?;
    let updated = sqlx::query("UPDATE users SET name = ? WHERE id = ?")
        .bind(&name)
        .bind(&session.user_id)
        .execute(&mut *tx)
        .await?;
    if updated.rows_affected() == 0 {
        return Err(SlabError::not_found("Account not found."));
    }

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "account.profile_updated",
            "user",
            &session.user_id,
            &json!({ "name": name }),
        )
        .await?;
    tx.commit().await?;

    if wants_json(&headers) {
        return Ok((StatusCode::OK, Json(UpdateProfileOutput { name })).into_response());
    }

    Ok(flash_redirect_for(
        &ctx,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success("Name updated."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    #[tokio::test]
    async fn signed_in_user_updates_their_name_and_validates_length() {
        let app = crate::test_app().await;

        app.post_plain_form("/account/profile", "name=Anon")
            .await
            .assert_unauthorized();

        let member_cookie = app.acting_as("usr_member", "member").await;

        app.post_plain_form_with_cookie("/account/profile", &member_cookie, "name=A")
            .await
            .assert_status(StatusCode::UNPROCESSABLE_ENTITY);

        app.post_plain_form_with_cookie("/account/profile", &member_cookie, "name=Elena+Vance")
            .await
            .assert_redirect("/account");

        let (stored_name,): (String,) =
            sqlx::query_as("SELECT name FROM users WHERE id = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(stored_name, "Elena Vance");

        // Updated name appears on both /account and /organization.
        app.get_with_cookie("/account", &member_cookie)
            .await
            .assert_ok()
            .assert_contains("Elena Vance");
        app.get_with_cookie("/organization", &member_cookie)
            .await
            .assert_ok()
            .assert_contains("Elena Vance");

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "account.profile_updated" && a.target_id == "usr_member"));
    }
}
