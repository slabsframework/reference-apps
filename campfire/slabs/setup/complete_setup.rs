use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/setup", handle)
        .name("setup.complete_setup")
        .summary("First-run setup: create account, admin user, default General room, and session in one atomic transaction")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub account_name: String,
    pub admin_name: String,
    pub admin_handle: String,
    pub admin_email: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub account_id: String,
    pub account_name: String,
    pub join_code: String,
    pub admin_user_id: String,
    pub general_room_id: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
    let account_name = input.account_name.trim();
    let admin_name = input.admin_name.trim();
    let admin_handle = input
        .admin_handle
        .trim()
        .trim_start_matches('@')
        .to_lowercase();
    let admin_email = input.admin_email.trim().to_lowercase();

    if account_name.is_empty() {
        return Err(SlabError::validation("account_name", "cannot be empty"));
    }
    if admin_name.is_empty() {
        return Err(SlabError::validation("admin_name", "cannot be empty"));
    }
    if admin_handle.is_empty()
        || !admin_handle
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(SlabError::validation(
            "admin_handle",
            "must be alphanumeric or underscore",
        ));
    }
    if !admin_email.contains('@') {
        return Err(SlabError::validation(
            "admin_email",
            "must be a valid email",
        ));
    }
    if input.password.len() < 8 {
        return Err(SlabError::validation(
            "password",
            "must be at least 8 characters",
        ));
    }

    let password_hash = ctx.auth.hash_password(&input.password)?;

    let mut tx = ctx.db.begin().await?;

    let existing: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM accounts")
        .fetch_one(&mut *tx)
        .await?;
    if existing.0 > 0 {
        return Err(SlabError::conflict(
            "workspace setup has already been completed",
        ));
    }

    let account_id = id::new("acc");
    let join_code = id::new("join");
    let admin_id = id::new("usr");
    let room_id = id::new("rm");
    let membership_id = id::new("mem");

    sqlx::query("INSERT INTO accounts (id, name, join_code) VALUES (?, ?, ?)")
        .bind(&account_id)
        .bind(account_name)
        .bind(&join_code)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "INSERT INTO users (id, account_id, handle, name, email, password_hash, role)
         VALUES (?, ?, ?, ?, ?, ?, 'admin')",
    )
    .bind(&admin_id)
    .bind(&account_id)
    .bind(&admin_handle)
    .bind(admin_name)
    .bind(&admin_email)
    .bind(&password_hash)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO rooms (id, account_id, name, kind, creator_id)
         VALUES (?, ?, 'General', 'open', ?)",
    )
    .bind(&room_id)
    .bind(&account_id)
    .bind(&admin_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO memberships (id, room_id, user_id, involvement)
         VALUES (?, ?, ?, 'everything')",
    )
    .bind(&membership_id)
    .bind(&room_id)
    .bind(&admin_id)
    .execute(&mut *tx)
    .await?;

    let (_session, cookie) = ctx
        .auth
        .create_session_in_tx(&mut tx, &admin_id, "admin", 30)
        .await?;

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        jar.add(cookie),
        Json(Output {
            account_id,
            account_name: account_name.to_string(),
            join_code,
            admin_user_id: admin_id,
            general_room_id: room_id,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn setup_creates_account_admin_general_room_and_blocks_repeat() {
        let app = crate::test_app().await;

        let res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "37signals",
                    "admin_name": "David",
                    "admin_handle": "dhh",
                    "admin_email": "dhh@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;

        assert_eq!(res.status, StatusCode::CREATED);
        assert!(res.session_cookie().is_some());
        let body: Value = res.json();
        assert_eq!(body["account_name"], "37signals");
        assert!(body["general_room_id"].as_str().unwrap().starts_with("rm_"));

        // Second setup attempt must fail with 409 Conflict
        let second = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Another",
                    "admin_name": "Bob",
                    "admin_handle": "bob",
                    "admin_email": "bob@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        assert_eq!(second.status, StatusCode::CONFLICT);
    }
}
