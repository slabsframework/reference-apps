use axum::{extract::State, Json};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/auth/me", handle)
        .name("auth.me")
        .summary("Return the currently authenticated user profile")
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Output {
    pub id: String,
    pub account_id: String,
    pub handle: String,
    pub name: String,
    pub email: String,
    pub role: String,
    pub created_at: String,
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Json<Output>> {
    let session = ctx.auth.require_session(&jar).await?;

    let user: Output = sqlx::query_as(
        "SELECT id, account_id, handle, name, email, role, created_at
         FROM users
         WHERE id = ?",
    )
    .bind(&session.user_id)
    .fetch_one(ctx.db.pool())
    .await?;

    Ok(Json(user))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn me_returns_profile_for_authenticated_user_and_rejects_anonymous() {
        let app = crate::test_app().await;

        let anon = app.get("/api/auth/me").await;
        assert_eq!(anon.status, StatusCode::UNAUTHORIZED);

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
        assert_eq!(setup_res.status, StatusCode::CREATED);
        let cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();

        let me_res = app.get_with_cookie("/api/auth/me", &cookie).await;
        assert_eq!(me_res.status, StatusCode::OK);
        let me: Value = me_res.json();
        assert_eq!(me["id"], setup["admin_user_id"]);
        assert_eq!(me["account_id"], setup["account_id"]);
        assert_eq!(me["handle"], "alice");
        assert_eq!(me["email"], "alice@example.com");
        assert_eq!(me["role"], "admin");
    }
}
