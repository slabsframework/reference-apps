use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/bots", handle)
        .name("bots.create_bot")
        .summary("Admin-only: create a webhook bot and return its one-time secret token")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub name: String,
    pub token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let admin = ctx.auth.require_admin(&jar).await?;
    let name = input.name.trim();
    if name.is_empty() {
        return Err(SlabError::validation("name", "bot name cannot be empty"));
    }

    let (account_id,): (String,) = sqlx::query_as("SELECT account_id FROM users WHERE id = ?")
        .bind(&admin.user_id)
        .fetch_one(ctx.db.pool())
        .await?;

    let bot_id = id::new("bot");
    let raw_token = ctx.auth.generate_token();
    let token_hash = ctx.auth.hash_token(&raw_token);

    sqlx::query(
        "INSERT INTO bots (id, account_id, name, token_hash, created_by_user_id)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&bot_id)
    .bind(&account_id)
    .bind(name)
    .bind(&token_hash)
    .bind(&admin.user_id)
    .execute(ctx.db.pool())
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(Output {
            id: bot_id,
            name: name.to_string(),
            token: raw_token,
        }),
    ))
}
