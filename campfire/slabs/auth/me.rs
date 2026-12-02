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
