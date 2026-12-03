use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/session", handle)
        .name("auth.sign_in")
        .summary(
            "Rate-limited constant-time Argon2id sign-in rotating into an HttpOnly DB-backed session cookie",
        )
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
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
    let email = input.email.trim().to_lowercase();
    ctx.rate_limit.check_pair(
        &format!("sign_in:ip:{ip}"),
        20,
        &format!("sign_in:email:{email}"),
        5,
        60,
    )?;

    let user: Option<UserRow> = sqlx::query_as(
        "SELECT id, name, email, password_hash, role
         FROM users
         WHERE email = ? AND active = 1",
    )
    .bind(&email)
    .fetch_optional(ctx.db.reader())
    .await?;

    let valid = ctx
        .auth
        .verify_password_constant_time(
            &input.password,
            user.as_ref().map(|u| u.password_hash.as_str()),
        )
        .await?;

    if !valid {
        return Err(SlabError::unauthorized("invalid email or password"));
    }

    let Some(user) = user else {
        return Err(SlabError::unauthorized("invalid email or password"));
    };

    let mut tx = ctx.db.begin().await?;
    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user.id, &user.role, 30)
        .await?;
    tx.commit().await?;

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
