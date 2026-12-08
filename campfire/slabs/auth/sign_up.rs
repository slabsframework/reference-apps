use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/auth/sign-up", handle)
        .name("auth.sign_up")
        .summary("Register a member using workspace join code, auto-join open rooms, create session, enqueue welcome email")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub join_code: String,
    pub name: String,
    pub handle: String,
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub user_id: String,
    pub handle: String,
    pub name: String,
    pub email: String,
    pub role: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
    let join_code = input.join_code.trim();
    let name = input.name.trim();
    let handle = input.handle.trim().trim_start_matches('@').to_lowercase();
    let email = input.email.trim().to_lowercase();

    crate::discovered_slabs::_limits::check_sign_up(&ctx, &ip, &email)?;

    let mut v = Validate::new();
    v.required("join_code", join_code)
        .required("name", name)
        .max_len("name", name, 80)
        .required("handle", &handle)
        .max_len("handle", &handle, 40)
        .check(
            "handle",
            handle.is_empty()
                || handle
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "must be alphanumeric or underscore",
        )
        .email("email", &email)
        .password_len(
            "password",
            &input.password,
            8,
            ctx.auth.max_password_chars(),
        );
    v.finish()?;

    // Pre-validate join code before expensive Argon2id hashing to prevent pre-auth CPU DoS.
    let precheck_account: Option<(String,)> =
        sqlx::query_as("SELECT id FROM accounts WHERE join_code = ?")
            .bind(join_code)
            .fetch_optional(ctx.db.reader())
            .await?;
    if precheck_account.is_none() {
        return Err(SlabError::forbidden("invalid join code"));
    }

    let password_hash = ctx.auth.hash_password(&input.password).await?;
    let mut tx = ctx.db.begin().await?;

    let account: Option<(String, String)> =
        sqlx::query_as("SELECT id, name FROM accounts WHERE join_code = ?")
            .bind(join_code)
            .fetch_optional(&mut *tx)
            .await?;

    let Some((account_id, account_name)) = account else {
        return Err(SlabError::forbidden("invalid join code"));
    };

    let duplicate: Option<(String,)> =
        sqlx::query_as("SELECT id FROM users WHERE email = ? OR handle = ? LIMIT 1")
            .bind(&email)
            .bind(&handle)
            .fetch_optional(&mut *tx)
            .await?;
    if duplicate.is_some() {
        return Err(SlabError::conflict("email or handle is already taken"));
    }

    let user_id = id::new("usr");
    sqlx::query(
        "INSERT INTO users (id, account_id, handle, name, email, password_hash, role)
         VALUES (?, ?, ?, ?, ?, ?, 'member')",
    )
    .bind(&user_id)
    .bind(&account_id)
    .bind(&handle)
    .bind(name)
    .bind(&email)
    .bind(&password_hash)
    .execute(&mut *tx)
    .await?;

    // Auto-join all open rooms in the account
    let open_rooms: Vec<(String,)> =
        sqlx::query_as("SELECT id FROM rooms WHERE account_id = ? AND kind = 'open'")
            .bind(&account_id)
            .fetch_all(&mut *tx)
            .await?;

    for (room_id,) in open_rooms {
        let mem_id = id::new("mem");
        sqlx::query(
            "INSERT OR IGNORE INTO memberships (id, room_id, user_id, involvement)
             VALUES (?, ?, ?, 'everything')",
        )
        .bind(&mem_id)
        .bind(&room_id)
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
    }

    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user_id, "member", 30)
        .await?;

    // Transactional outbox: welcome email job commits atomically with user creation
    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "send_welcome_email",
            json!({
                "user_id": user_id,
                "account_name": account_name,
            }),
        )
        .await?;

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        jar.add(cookie),
        Json(Output {
            user_id,
            handle,
            name: name.to_string(),
            email,
            role: "member".to_string(),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn sign_up_auto_joins_open_rooms_and_sends_welcome_email() {
        let app = crate::test_app().await;

        let setup: Value = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Campfire HQ",
                    "admin_name": "Admin",
                    "admin_handle": "admin",
                    "admin_email": "admin@example.com",
                    "password": "password123"
                }),
            )
            .await
            .json();

        let join_code = setup["join_code"].as_str().unwrap();

        let res = app
            .post_json(
                "/api/auth/sign-up",
                &json!({
                    "join_code": join_code,
                    "name": "Jason",
                    "handle": "jason",
                    "email": "jason@example.com",
                    "password": "password123"
                }),
            )
            .await;

        assert_eq!(res.status, StatusCode::CREATED);
        let cookie = res.session_cookie().expect("session cookie");

        let drained = app.drain_jobs().await;
        assert_eq!(drained, 1);

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, "jason@example.com");
        assert!(emails[0].subject.contains("Campfire HQ"));

        let rooms: Value = app.get_with_cookie("/api/rooms", &cookie).await.json();
        assert_eq!(rooms["rooms"].as_array().unwrap().len(), 1);
    }
}
