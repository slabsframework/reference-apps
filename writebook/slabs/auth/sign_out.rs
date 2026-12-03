use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde_json::{json, Value};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::delete("/api/session", handle)
        .name("auth.sign_out")
        .summary("Revoke current session and clear the session cookie")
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
    use axum::{
        body::Body,
        http::{Method, Request, StatusCode},
    };
    use serde_json::{json, Value};

    #[tokio::test]
    async fn sign_out_revokes_session_and_is_idempotent_without_cookie() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "SignOut Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let out = app.delete_with_cookie("/api/session", &cookie).await;
        assert_eq!(out.status, StatusCode::OK);
        let body: Value = out.json();
        assert_eq!(body["ok"], true);

        // Revoked session cookie is no longer accepted
        let after = app
            .post_json_with_cookie("/api/books", &cookie, &json!({ "title": "Should Fail" }))
            .await;
        assert_eq!(after.status, StatusCode::UNAUTHORIZED);

        // Anonymous sign-out succeeds idempotently
        let anon_req = Request::builder()
            .method(Method::DELETE)
            .uri("/api/session")
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.request(anon_req).await.status, StatusCode::OK);
    }
}
