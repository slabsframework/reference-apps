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
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
    let email = input.email.trim().to_lowercase();
    ctx.rate_limit
        .check_in("sign_in_ip", &ip.to_string(), 20, 60)?;
    ctx.rate_limit.check_in("sign_in_email", &email, 5, 60)?;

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

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn signs_in_valid_user_and_rejects_bad_credentials() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/first_run",
            &json!({
                "account_name": "SignIn Press",
                "admin_name": "Ada",
                "admin_email": "ada@example.com",
                "password": "super-secret-password"
            }),
        )
        .await;

        let wrong_pw = app
            .post_json(
                "/api/session",
                &json!({
                    "email": "ada@example.com",
                    "password": "wrong-password"
                }),
            )
            .await;
        assert_eq!(wrong_pw.status, StatusCode::UNAUTHORIZED);

        let unknown = app
            .post_json(
                "/api/session",
                &json!({
                    "email": "nobody@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);

        let ok = app
            .post_json(
                "/api/session",
                &json!({
                    "email": "ADA@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        assert_eq!(ok.status, StatusCode::OK);
        let cookie = ok.session_cookie().unwrap();
        let body: Value = ok.json();
        assert_eq!(body["email"], "ada@example.com");
        assert_eq!(body["role"], "admin");

        let authed = app
            .post_json_with_cookie("/api/books", &cookie, &json!({ "title": "Auth Check" }))
            .await;
        assert_eq!(authed.status, StatusCode::CREATED);
    }

    #[tokio::test]
    async fn throttles_one_email_without_blocking_others() {
        let app = crate::test_app().await;
        app.post_json(
            "/api/first_run",
            &json!({
                "account_name": "Throttle Press",
                "admin_name": "Ada",
                "admin_email": "ada@example.com",
                "password": "super-secret-password"
            }),
        )
        .await;

        for _ in 0..5 {
            let res = app
                .post_json(
                    "/api/session",
                    &json!({ "email": "target@example.com", "password": "wrong-password" }),
                )
                .await;
            assert_eq!(res.status, StatusCode::UNAUTHORIZED);
        }
        let throttled = app
            .post_json(
                "/api/session",
                &json!({ "email": "target@example.com", "password": "wrong-password" }),
            )
            .await;
        assert_eq!(throttled.status, StatusCode::TOO_MANY_REQUESTS);

        let other = app
            .post_json(
                "/api/session",
                &json!({ "email": "ada@example.com", "password": "super-secret-password" }),
            )
            .await;
        assert_eq!(other.status, StatusCode::OK);
    }
}
