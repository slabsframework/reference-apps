use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::flash_redirect_for;

pub fn slab() -> SlabDef {
    SlabDef::post("/account/tokens/{token_id}/delete", handle)
        .name("settings.delete_api_token")
        .summary("Revoke one of the signed-in user's personal access tokens")
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    Path(token_id): Path<String>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check(&format!("token_delete:{}", session.user_id), 30, 300)?;

    // Tokens belong to the user, so any of their own tokens can be deleted from
    // any organization. The organization binding cascades with the token row.
    let mut tx = ctx.db.begin().await?;
    let token: Option<(String,)> =
        sqlx::query_as("SELECT description FROM slabs_access_tokens WHERE id = ? AND user_id = ?")
            .bind(&token_id)
            .bind(&session.user_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((description,)) = token else {
        return Err(SlabError::not_found("Token not found."));
    };

    sqlx::query("DELETE FROM slabs_access_tokens WHERE id = ? AND user_id = ?")
        .bind(&token_id)
        .bind(&session.user_id)
        .execute(&mut *tx)
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "user.token_deleted",
            "access_token",
            &token_id,
            &json!({ "description": description }),
        )
        .await?;
    tx.commit().await?;

    Ok(flash_redirect_for(
        &ctx,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success("Token deleted."),
    ))
}

#[cfg(test)]
mod tests {
    async fn token_rows(app: &slabs::test::TestApp, token_id: &str) -> (i64, i64) {
        let (tokens,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_access_tokens WHERE id = ?")
                .bind(token_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let (bindings,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organization_access_tokens WHERE token_id = ?")
                .bind(token_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        (tokens, bindings)
    }

    #[tokio::test]
    async fn owner_deletes_a_token_and_it_stops_working() {
        let app = crate::test_app().await;
        let (token_id, token) =
            crate::org_token(&app, "usr_member", "org_beacon", "CI token", "write").await;
        let path = format!("/account/tokens/{token_id}/delete");
        app.get_with_bearer("/monitors", &token).await.assert_ok();

        app.post_plain_form(&path, "").await.assert_unauthorized();

        let other_cookie = app.acting_as("usr_admin", "admin").await;
        app.post_plain_form_with_cookie(&path, &other_cookie, "")
            .await
            .assert_not_found();
        assert_eq!(token_rows(&app, &token_id).await, (1, 1));

        let cookie = app.acting_as("usr_member", "member").await;
        app.post_plain_form_with_cookie(&path, &cookie, "")
            .await
            .assert_redirect("/account");
        assert_eq!(token_rows(&app, &token_id).await, (0, 0));
        app.get_with_bearer("/monitors", &token)
            .await
            .assert_unauthorized();

        app.post_plain_form_with_cookie(&path, &cookie, "")
            .await
            .assert_not_found();

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "user.token_deleted" && a.target_id == token_id));
    }

    #[tokio::test]
    async fn deleting_a_token_frees_a_slot_under_the_limit() {
        let app = crate::test_app().await;
        let mut first = String::new();
        for idx in 1..=5 {
            let (token_id, _) = crate::org_token(
                &app,
                "usr_member",
                "org_beacon",
                &format!("Token {idx}"),
                "read",
            )
            .await;
            if idx == 1 {
                first = token_id;
            }
        }
        let cookie = app.acting_as("usr_member", "member").await;
        let create = serde_json::json!({ "description": "Token 6", "permission": "read" });
        app.post_json_with_cookie("/api/tokens", &cookie, &create)
            .await
            .assert_status(axum::http::StatusCode::CONFLICT);

        app.post_plain_form_with_cookie(&format!("/account/tokens/{first}/delete"), &cookie, "")
            .await
            .assert_redirect("/account");
        app.post_json_with_cookie("/api/tokens", &cookie, &create)
            .await
            .assert_created();
    }
}
