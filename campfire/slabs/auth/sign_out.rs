use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde_json::{json, Value};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/auth/sign-out", handle)
        .name("auth.sign_out")
        .summary("Revoke current DB session and clear the session cookie")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
) -> SlabResult<(StatusCode, CookieJar, Json<Value>)> {
    let removal_cookie = ctx.auth.destroy_session(&jar).await?;
    Ok((
        StatusCode::OK,
        jar.add(removal_cookie),
        Json(json!({ "ok": true })),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn sign_out_revokes_session_and_is_idempotent_without_cookie() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Campfire",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();

        let before = app.get_with_cookie("/api/auth/me", &cookie).await;
        assert_eq!(before.status, StatusCode::OK);

        let sign_out = app
            .post_empty_with_cookie("/api/auth/sign-out", &cookie)
            .await;
        assert_eq!(sign_out.status, StatusCode::OK);
        let body: Value = sign_out.json();
        assert_eq!(body["ok"], true);

        let after = app.get_with_cookie("/api/auth/me", &cookie).await;
        assert_eq!(after.status, StatusCode::UNAUTHORIZED);

        // Signing out without a session remains safe and idempotent
        let anon_sign_out = app.post_json("/api/auth/sign-out", &json!({})).await;
        assert_eq!(anon_sign_out.status, StatusCode::OK);
    }
}
