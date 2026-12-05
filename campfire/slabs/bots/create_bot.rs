use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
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
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let admin = ctx.auth.require_admin(&jar).await?;
    let name = input.name.trim();
    let mut v = Validate::new();
    v.required("name", name).max_len("name", name, 80);
    v.finish()?;

    let (account_id,): (String,) = sqlx::query_as("SELECT account_id FROM users WHERE id = ?")
        .bind(&admin.user_id)
        .fetch_one(ctx.db.reader())
        .await?;

    let bot_id = id::new("bot");
    let raw_token = ctx.auth.generate_token();
    let token_hash = ctx.auth.hash_token(&raw_token);

    let mut tx = ctx.db.begin().await?;
    sqlx::query(
        "INSERT INTO bots (id, account_id, name, token_hash, created_by_user_id)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&bot_id)
    .bind(&account_id)
    .bind(name)
    .bind(&token_hash)
    .bind(&admin.user_id)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&admin.user_id),
            "bot.created",
            "bot",
            &bot_id,
            &json!({ "account_id": account_id, "name": name }),
        )
        .await?;

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(Output {
            id: bot_id,
            name: name.to_string(),
            token: raw_token,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn create_bot_requires_admin_validates_name_and_hashes_token() {
        let app = crate::test_app().await;

        let anon = app
            .post_json("/api/bots", &json!({ "name": "DeployBot" }))
            .await;
        assert_eq!(anon.status, StatusCode::UNAUTHORIZED);

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Bots HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let admin_cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let join_code = setup["join_code"].as_str().unwrap();

        let bob_res = app
            .post_json(
                "/api/auth/sign-up",
                &json!({
                    "join_code": join_code,
                    "name": "Bob",
                    "handle": "bob",
                    "email": "bob@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let bob_cookie = bob_res.session_cookie().unwrap();

        let forbidden = app
            .post_json_with_cookie("/api/bots", &bob_cookie, &json!({ "name": "Sneaky" }))
            .await;
        assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

        let invalid = app
            .post_json_with_cookie("/api/bots", &admin_cookie, &json!({ "name": "   " }))
            .await;
        assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);

        let created = app
            .post_json_with_cookie("/api/bots", &admin_cookie, &json!({ "name": "DeployBot" }))
            .await;
        assert_eq!(created.status, StatusCode::CREATED);
        let bot: Value = created.json();
        let bot_id = bot["id"].as_str().unwrap();
        let raw_token = bot["token"].as_str().unwrap();
        assert!(bot_id.starts_with("bot_"));
        assert_eq!(bot["name"], "DeployBot");
        assert!(!raw_token.is_empty());

        let (stored_hash,): (String,) = sqlx::query_as("SELECT token_hash FROM bots WHERE id = ?")
            .bind(bot_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_ne!(stored_hash, raw_token);

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|entry| entry.action == "bot.created" && entry.target_id == bot_id));
    }
}
