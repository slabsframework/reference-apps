use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/auth/sign-in", handle)
        .name("auth.sign_in")
        .summary(
            "Authenticate user by email and password, rotating any prior session and issuing an HttpOnly DB-backed session cookie",
        )
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Input {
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

#[derive(sqlx::FromRow)]
struct UserRow {
    id: String,
    handle: String,
    name: String,
    email: String,
    password_hash: String,
    role: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
    let email = input.email.trim().to_lowercase();
    ctx.rate_limit.check_pair(
        &format!("sign_in:ip:{ip}"),
        20,
        &format!("sign_in:email:{email}"),
        10,
        60,
    )?;

    let user: Option<UserRow> = sqlx::query_as(
        "SELECT id, handle, name, email, password_hash, role FROM users WHERE email = ?",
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

    let Some(user) = user.filter(|_| valid) else {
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
            handle: user.handle,
            name: user.name,
            email: user.email,
            role: user.role,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    #[tokio::test]
    async fn sign_in_rotates_prior_session_and_rejects_bad_password() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Rotate HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        assert_eq!(setup_res.status, StatusCode::CREATED);
        let old_cookie = setup_res.session_cookie().unwrap();

        // Wrong password returns 401
        let bad = app
            .post_json(
                "/api/auth/sign-in",
                &json!({ "email": "alice@example.com", "password": "wrong-password" }),
            )
            .await;
        assert_eq!(bad.status, StatusCode::UNAUTHORIZED);

        // Signing in with an existing session cookie rotates and revokes the old session
        let rotated = app
            .post_json_with_cookie(
                "/api/auth/sign-in",
                &old_cookie,
                &json!({ "email": "alice@example.com", "password": "password123" }),
            )
            .await;
        assert_eq!(rotated.status, StatusCode::OK);
        let new_cookie = rotated.session_cookie().unwrap();
        assert_ne!(old_cookie, new_cookie);

        // Old cookie is now revoked
        let old_me = app.get_with_cookie("/api/auth/me", &old_cookie).await;
        assert_eq!(old_me.status, StatusCode::UNAUTHORIZED);

        // New cookie works
        let new_me = app.get_with_cookie("/api/auth/me", &new_cookie).await;
        assert_eq!(new_me.status, StatusCode::OK);
    }
}
