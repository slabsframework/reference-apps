use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/join/{join_code}", handle)
        .name("auth.join_account")
        .summary(
            "Join the Writebook account using a valid join code, creating a member user and rotating session",
        )
        .public()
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
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    Path(join_code): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
    let name = input.name.trim();
    let email = input.email.trim().to_lowercase();
    let code = join_code.trim();

    ctx.rate_limit
        .check_in("join_ip", &ip.to_string(), 10, 60)?;
    ctx.rate_limit.check_in("join_email", &email, 5, 60)?;

    let mut v = Validate::new();
    v.required("name", name)
        .max_len("name", name, 120)
        .email("email", &email)
        .password_len(
            "password",
            &input.password,
            8,
            ctx.auth.max_password_chars(),
        );
    v.finish()?;

    // Validate join code and email uniqueness BEFORE running Argon2id to prevent pre-auth CPU DoS.
    let account: Option<(String,)> = sqlx::query_as("SELECT id FROM accounts WHERE join_code = ?")
        .bind(code)
        .fetch_optional(ctx.db.reader())
        .await?;
    if account.is_none() {
        return Err(SlabError::not_found("invalid join code"));
    }

    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(ctx.db.reader())
        .await?;
    if existing.is_some() {
        return Err(SlabError::conflict("email is already registered"));
    }

    let password_hash = ctx.auth.hash_password(&input.password).await?;
    let now = ctx.clock.now_rfc3339();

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
        .rotate_session_in_tx(&mut tx, &jar, &user_id, "member", 30)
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

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn joins_account_with_valid_code_and_rejects_invalid_or_duplicate() {
        let app = crate::test_app().await;

        let setup: Value = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Join Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await
            .json();
        let join_code = setup["join_code"].as_str().unwrap();

        let bad_code = app
            .post_json(
                "/api/join/wrong-code",
                &json!({
                    "name": "Bob",
                    "email": "bob@example.com",
                    "password": "member-secret-password"
                }),
            )
            .await;
        assert_eq!(bad_code.status, StatusCode::NOT_FOUND);

        let joined = app
            .post_json(
                &format!("/api/join/{join_code}"),
                &json!({
                    "name": "Bob",
                    "email": "BOB@example.com",
                    "password": "member-secret-password"
                }),
            )
            .await;
        assert_eq!(joined.status, StatusCode::CREATED);
        assert!(joined.session_cookie().is_some());
        let body: Value = joined.json();
        assert_eq!(body["email"], "bob@example.com");
        assert_eq!(body["role"], "member");

        let dup = app
            .post_json(
                &format!("/api/join/{join_code}"),
                &json!({
                    "name": "Bob Two",
                    "email": "bob@example.com",
                    "password": "another-secret-password"
                }),
            )
            .await;
        assert_eq!(dup.status, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn join_validates_password_length_without_trimming() {
        let app = crate::test_app().await;
        let setup: Value = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Join Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await
            .json();
        let url = format!("/api/join/{}", setup["join_code"].as_str().unwrap());
        let join = |email: &str, password: String| json!({ "name": "Bob", "email": email, "password": password });

        let short = app
            .post_json(&url, &join("bob@example.com", "short".into()))
            .await;
        assert_eq!(short.status, StatusCode::UNPROCESSABLE_ENTITY);

        let long = app
            .post_json(&url, &join("bob@example.com", "x".repeat(129)))
            .await;
        assert_eq!(long.status, StatusCode::UNPROCESSABLE_ENTITY);

        // Seven spaces and a letter is eight characters. A trimmed check would count one.
        let spaced = app
            .post_json(&url, &join("bob@example.com", "       a".into()))
            .await;
        assert_eq!(spaced.status, StatusCode::CREATED);
    }
}
