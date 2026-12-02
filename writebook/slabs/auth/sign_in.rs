use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/session", handle)
        .name("auth.sign_in")
        .summary("Rate-limited Argon2id sign-in issuing an HttpOnly DB-backed session cookie")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub user_id: String,
    pub name: String,
    pub email: String,
    pub role: String,
}

#[derive(sqlx::FromRow)]
struct UserRow {
    id: String,
    name: String,
    email: String,
    password_hash: String,
    role: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
    let email = input.email.trim().to_lowercase();
    ctx.rate_limit.check(&format!("sign_in:{email}"), 5, 60)?;

    let user: Option<UserRow> = sqlx::query_as(
        "SELECT id, name, email, password_hash, role
         FROM users
         WHERE email = ? AND active = 1",
    )
    .bind(&email)
    .fetch_optional(ctx.db.reader())
    .await?;

    let Some(user) = user else {
        return Err(SlabError::unauthorized("invalid email or password"));
    };

    if !ctx
        .auth
        .verify_password(&input.password, &user.password_hash)
    {
        return Err(SlabError::unauthorized("invalid email or password"));
    }

    let (_session, cookie) = ctx.auth.create_session(&user.id, &user.role, 30).await?;

    Ok((
        StatusCode::OK,
        jar.add(cookie),
        Json(Output {
            user_id: user.id,
            name: user.name,
            email: user.email,
            role: user.role,
        }),
    ))
}
