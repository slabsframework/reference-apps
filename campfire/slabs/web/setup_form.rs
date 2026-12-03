use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Form,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/setup", handle)
        .name("web.setup_form")
        .summary("HTMX form handler for first-run Campfire setup")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub account_name: String,
    pub admin_name: String,
    pub admin_handle: String,
    pub admin_email: String,
    pub password: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    Form(input): Form<Input>,
) -> SlabResult<Response> {
    ctx.rate_limit
        .check_pair(&format!("setup:ip:{ip}"), 10, "setup:global", 20, 60)?;

    let account_name = input.account_name.trim();
    let admin_name = input.admin_name.trim();
    let admin_handle = input
        .admin_handle
        .trim()
        .trim_start_matches('@')
        .to_lowercase();
    let admin_email = input.admin_email.trim().to_lowercase();

    let mut v = Validate::new();
    v.required("account_name", account_name)
        .max_len("account_name", account_name, 80)
        .required("admin_name", admin_name)
        .max_len("admin_name", admin_name, 80)
        .required("admin_handle", &admin_handle)
        .max_len("admin_handle", &admin_handle, 40)
        .check(
            "admin_handle",
            admin_handle.is_empty()
                || admin_handle
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "must be alphanumeric or underscore",
        )
        .email("admin_email", &admin_email)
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

    // Pre-check account existence before expensive Argon2id hashing to prevent pre-auth CPU DoS.
    let (precheck_existing,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM accounts")
        .fetch_one(ctx.db.reader())
        .await?;
    if precheck_existing > 0 {
        return Ok(htmx::redirect("/"));
    }

    let password_hash = ctx.auth.hash_password(&input.password).await?;
    let mut tx = ctx.db.begin().await?;

    let (existing,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM accounts")
        .fetch_one(&mut *tx)
        .await?;
    if existing > 0 {
        return Ok(htmx::redirect("/"));
    }

    let account_id = id::new("acc");
    let join_code = id::new("join");
    let admin_id = id::new("usr");
    let room_id = id::new("rm");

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
        "INSERT INTO rooms (id, account_id, name, kind, creator_id) VALUES (?, ?, 'General', 'open', ?)",
    )
    .bind(&room_id)
    .bind(&account_id)
    .bind(&admin_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO memberships (id, room_id, user_id, involvement) VALUES (?, ?, ?, 'everything')",
    )
    .bind(id::new("mem"))
    .bind(&room_id)
    .bind(&admin_id)
    .execute(&mut *tx)
    .await?;

    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &admin_id, "admin", 30)
        .await?;
    tx.commit().await?;

    Ok((
        jar.add(cookie),
        htmx::redirect(&format!("/rooms/{room_id}")),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };

    fn setup_form_post(body: &str) -> Request<Body> {
        Request::builder()
            .method(Method::POST)
            .uri("/web/setup")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("hx-request", "true")
            .header("sec-fetch-site", "same-origin")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn setup_form_validates_creates_workspace_and_redirects_on_repeat() {
        let app = crate::test_app().await;

        let invalid = app
            .request(setup_form_post(
                "account_name=Acme&admin_name=Alice&admin_handle=alice&admin_email=bad-email&password=short",
            ))
            .await;
        assert_eq!(invalid.status, StatusCode::OK);
        assert!(invalid.text().contains("password"));
        assert!(invalid.session_cookie().is_none());

        let ok = app
            .request(setup_form_post(
                "account_name=Acme&admin_name=Alice&admin_handle=%40Alice&admin_email=alice%40example.com&password=password123",
            ))
            .await;
        assert_eq!(ok.status, StatusCode::OK);
        let cookie = ok.session_cookie().expect("expected session cookie");
        let redirect = ok
            .headers
            .get("hx-redirect")
            .and_then(|v| v.to_str().ok())
            .unwrap();
        assert!(redirect.starts_with("/rooms/rm_"));

        let me = app.get_with_cookie("/api/auth/me", &cookie).await;
        assert_eq!(me.status, StatusCode::OK);

        // Repeat setup redirects home without creating a second account
        let repeat = app
            .request(setup_form_post(
                "account_name=Second&admin_name=Bob&admin_handle=bob&admin_email=bob%40example.com&password=password123",
            ))
            .await;
        assert_eq!(repeat.status, StatusCode::OK);
        assert_eq!(
            repeat
                .headers
                .get("hx-redirect")
                .and_then(|v| v.to_str().ok()),
            Some("/")
        );
        let (accounts,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM accounts")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(accounts, 1);
    }
}
