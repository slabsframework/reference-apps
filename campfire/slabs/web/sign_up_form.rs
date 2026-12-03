use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Form,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/sign-up", handle)
        .name("web.sign_up_form")
        .summary("HTMX form handler for joining a Campfire workspace with a join code")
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

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    Form(input): Form<Input>,
) -> SlabResult<Response> {
    let join_code = input.join_code.trim();
    let name = input.name.trim();
    let handle = input.handle.trim().trim_start_matches('@').to_lowercase();
    let email = input.email.trim().to_lowercase();

    ctx.rate_limit.check_pair(
        &format!("sign_up:ip:{ip}"),
        10,
        &format!("sign_up:email:{email}"),
        5,
        60,
    )?;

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
        .min_len("password", &input.password, 8);
    if !v.is_empty() {
        let msg = v
            .errors()
            .iter()
            .map(|(field, errs)| format!("{field}: {}", errs.join(", ")))
            .collect::<Vec<_>>()
            .join(" · ");
        return Ok(maud! { (msg) }.into_response());
    }

    // Pre-validate join code before expensive Argon2id hashing to prevent pre-auth CPU DoS.
    let precheck_account: Option<(String,)> =
        sqlx::query_as("SELECT id FROM accounts WHERE join_code = ?")
            .bind(join_code)
            .fetch_optional(ctx.db.reader())
            .await?;
    if precheck_account.is_none() {
        return Ok(maud! { "Invalid workspace join code." }.into_response());
    }

    let password_hash = ctx.auth.hash_password(&input.password).await?;
    let mut tx = ctx.db.begin().await?;

    let account: Option<(String, String)> =
        sqlx::query_as("SELECT id, name FROM accounts WHERE join_code = ?")
            .bind(join_code)
            .fetch_optional(&mut *tx)
            .await?;

    let Some((account_id, account_name)) = account else {
        return Ok(maud! { "Invalid workspace join code." }.into_response());
    };

    let duplicate: Option<(String,)> =
        sqlx::query_as("SELECT id FROM users WHERE email = ? OR handle = ? LIMIT 1")
            .bind(&email)
            .bind(&handle)
            .fetch_optional(&mut *tx)
            .await?;
    if duplicate.is_some() {
        return Ok(maud! { "Email or handle is already taken." }.into_response());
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

    let open_rooms: Vec<(String,)> =
        sqlx::query_as("SELECT id FROM rooms WHERE account_id = ? AND kind = 'open'")
            .bind(&account_id)
            .fetch_all(&mut *tx)
            .await?;

    for (room_id,) in open_rooms {
        sqlx::query(
            "INSERT OR IGNORE INTO memberships (id, room_id, user_id, involvement) VALUES (?, ?, ?, 'everything')",
        )
        .bind(id::new("mem"))
        .bind(&room_id)
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
    }

    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user_id, "member", 30)
        .await?;
    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "send_welcome_email",
            json!({ "user_id": user_id, "account_name": account_name }),
        )
        .await?;
    tx.commit().await?;

    Ok((jar.add(cookie), htmx::redirect("/")).into_response())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::{json, Value};

    fn sign_up_post(body: &str) -> Request<Body> {
        Request::builder()
            .method(Method::POST)
            .uri("/web/sign-up")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("hx-request", "true")
            .header("sec-fetch-site", "same-origin")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn sign_up_form_validates_join_code_enrolls_member_and_rejects_duplicates() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "SignUp Web",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let setup: Value = setup_res.json();
        let join_code = setup["join_code"].as_str().unwrap();

        let bad_code = app
            .request(sign_up_post(
                "join_code=wrong&name=Bob&handle=bob&email=bob%40example.com&password=password123",
            ))
            .await;
        assert_eq!(bad_code.status, StatusCode::OK);
        assert!(bad_code.text().contains("Invalid workspace join code."));
        assert!(bad_code.session_cookie().is_none());

        let ok = app
            .request(sign_up_post(&format!(
                "join_code={join_code}&name=Bob&handle=bob&email=bob%40example.com&password=password123"
            )))
            .await;
        assert_eq!(ok.status, StatusCode::OK);
        assert_eq!(
            ok.headers.get("hx-redirect").and_then(|v| v.to_str().ok()),
            Some("/")
        );
        let bob_cookie = ok.session_cookie().expect("expected session cookie");
        assert_eq!(app.drain_jobs().await, 1);

        let rooms: Value = app.get_with_cookie("/api/rooms", &bob_cookie).await.json();
        assert_eq!(rooms["rooms"][0]["is_member"], true);

        let dup = app
            .request(sign_up_post(&format!(
                "join_code={join_code}&name=Bob2&handle=bob&email=bob%40example.com&password=password123"
            )))
            .await;
        assert_eq!(dup.status, StatusCode::OK);
        assert!(dup.text().contains("Email or handle is already taken."));
    }
}
