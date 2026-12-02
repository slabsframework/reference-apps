use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/join/{join_code}", handle)
        .name("auth.join_account")
        .summary("Join the Writebook account using a valid join code, creating a member user and session")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub name: String,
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

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(join_code): Path<String>,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
    let name = input.name.trim();
    let email = input.email.trim().to_lowercase();
    let code = join_code.trim();

    ctx.rate_limit.check(&format!("join:{email}"), 10, 60)?;

    if name.is_empty() {
        return Err(SlabError::validation("name", "cannot be empty"));
    }
    if !email.contains('@') {
        return Err(SlabError::validation("email", "must be a valid email"));
    }
    if input.password.len() < 8 {
        return Err(SlabError::validation(
            "password",
            "must be at least 8 characters",
        ));
    }

    let password_hash = ctx.auth.hash_password(&input.password)?;
    let now = Utc::now().to_rfc3339();

    let mut tx = ctx.db.begin().await?;

    let account: Option<(String,)> = sqlx::query_as("SELECT id FROM accounts WHERE join_code = ?")
        .bind(code)
        .fetch_optional(&mut *tx)
        .await?;

    if account.is_none() {
        return Err(SlabError::not_found("invalid join code"));
    }

    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?;
    if existing.is_some() {
        return Err(SlabError::conflict("email is already registered"));
    }

    let user_id = id::new("usr");
    sqlx::query(
        "INSERT INTO users (id, name, email, password_hash, role, active, created_at)
         VALUES (?, ?, ?, ?, 'member', 1, ?)",
    )
    .bind(&user_id)
    .bind(name)
    .bind(&email)
    .bind(&password_hash)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let (_session, cookie) = ctx
        .auth
        .create_session_in_tx(&mut tx, &user_id, "member", 30)
        .await?;

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        jar.add(cookie),
        Json(Output {
            user_id,
            name: name.to_string(),
            email,
            role: "member".to_string(),
        }),
    ))
}
