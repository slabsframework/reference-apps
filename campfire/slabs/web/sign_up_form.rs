use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;
use std::collections::BTreeMap;

use crate::discovered_slabs::_layout;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/sign-up", handle)
        .name("web.sign_up_form")
        .summary("HTMX form handler for joining a Campfire workspace with a join code")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub join_code: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub password: String,
}

fn render_sign_up_error(
    ctx: &AppCtx,
    headers: &HeaderMap,
    errors: &BTreeMap<String, Vec<String>>,
) -> Response {
    let partial = maud! {
        div class="space-y-1.5 text-left" {
            (error_summary(errors))
            (field_error(errors, "join_code"))
            (field_error(errors, "name"))
            (field_error(errors, "handle"))
            (field_error(errors, "email"))
            (field_error(errors, "password"))
        }
    };
    let full_page = _layout::auth(
        ctx,
        "Join workspace · Campfire",
        None,
        maud! {
            section class="cf-panel cf-shadow space-y-4" {
                h1 class="cf-auth-title" { "Could not create account" }
                (partial)
                div class="pt-2" {
                    a class="cf-btn w-full" href=(crate::routes::rooms::show_home()) { "Back to sign up" }
                }
            }
        },
    );
    htmx::form_error_response(headers, partial, full_page)
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<Input>,
) -> SlabResult<Response> {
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
    if !v.is_empty() {
        return Ok(render_sign_up_error(&ctx, &headers, v.errors()));
    }

    // Pre-validate join code before expensive Argon2id hashing to prevent pre-auth CPU DoS.
    let precheck_account: Option<(String,)> =
        sqlx::query_as("SELECT id FROM accounts WHERE join_code = ?")
            .bind(join_code)
            .fetch_optional(ctx.db.reader())
            .await?;
    if precheck_account.is_none() {
        let mut errs = Validate::new();
        errs.push("join_code", "Invalid workspace join code.");
        return Ok(render_sign_up_error(&ctx, &headers, errs.errors()));
    }

    let password_hash = ctx.auth.hash_password(&input.password).await?;
    let mut tx = ctx.db.begin().await?;

    let account: Option<(String, String)> =
        sqlx::query_as("SELECT id, name FROM accounts WHERE join_code = ?")
            .bind(join_code)
            .fetch_optional(&mut *tx)
            .await?;

    let Some((account_id, account_name)) = account else {
        let mut errs = Validate::new();
        errs.push("join_code", "Invalid workspace join code.");
        return Ok(render_sign_up_error(&ctx, &headers, errs.errors()));
    };

    let duplicate: Option<(String,)> =
        sqlx::query_as("SELECT id FROM users WHERE email = ? OR handle = ? LIMIT 1")
            .bind(&email)
            .bind(&handle)
            .fetch_optional(&mut *tx)
            .await?;
    if duplicate.is_some() {
        let mut errs = Validate::new();
        errs.push("email", "Email or handle is already taken.");
        return Ok(render_sign_up_error(&ctx, &headers, errs.errors()));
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

    Ok(htmx::flash_redirect_for(
        &ctx.auth,
        &headers,
        jar.add(cookie),
        crate::routes::rooms::show_home(),
        &Flash::success(format!("Welcome to {account_name}!")),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use serde_json::{json, Value};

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
            .post_form(
                "/web/sign-up",
                "join_code=wrong&name=Bob&handle=bob&email=bob%40example.com&password=password123",
            )
            .await;
        assert_eq!(bad_code.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(bad_code.text().contains("Invalid workspace join code."));
        assert!(bad_code.text().contains("data-field-error=\"join_code\""));
        assert!(bad_code.session_cookie().is_none());

        let ok = app
            .post_form(
                "/web/sign-up",
                &format!(
                    "join_code={join_code}&name=Bob&handle=bob&email=bob%40example.com&password=password123"
                ),
            )
            .await;
        assert_eq!(ok.status, StatusCode::OK);
        assert_eq!(
            ok.headers.get("hx-redirect").and_then(|v| v.to_str().ok()),
            Some("/")
        );
        assert!(ok.headers.get(header::LOCATION).is_none());
        let bob_cookie = ok.session_cookie().expect("expected session cookie");
        assert_eq!(app.drain_jobs().await, 1);

        let rooms: Value = app.get_with_cookie("/api/rooms", &bob_cookie).await.json();
        assert_eq!(rooms["rooms"][0]["is_member"], true);

        let dup = app
            .post_form(
                "/web/sign-up",
                &format!(
                    "join_code={join_code}&name=Bob2&handle=bob&email=bob%40example.com&password=password123"
                ),
            )
            .await;
        assert_eq!(dup.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(dup.text().contains("Email or handle is already taken."));
        assert!(dup.text().contains("data-form-errors=\"true\""));

        // Leading and trailing spaces count toward the password length.
        let spaces = app
            .post_form(
                "/web/sign-up",
                &format!(
                    "join_code={join_code}&name=Cy&handle=cy&email=cy%40example.com&password=a+++++++"
                ),
            )
            .await;
        assert_eq!(spaces.status, StatusCode::OK);
        assert!(spaces.headers.get("hx-redirect").is_some());

        let short = app
            .post_form(
                "/web/sign-up",
                &format!(
                    "join_code={join_code}&name=Di&handle=di&email=di%40example.com&password=+++++++"
                ),
            )
            .await;
        assert_eq!(short.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(short.text().contains("data-field-error=\"password\""));

        // Without HTMX the same slab answers with a 303 so the form still works
        let plain = app
            .post_plain_form(
                "/web/sign-up",
                &format!(
                    "join_code={join_code}&name=Carol&handle=carol&email=carol%40example.com&password=password123"
                ),
            )
            .await;
        assert_eq!(plain.status, StatusCode::SEE_OTHER);
        assert_eq!(
            plain
                .headers
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("/")
        );
        assert!(plain.session_cookie().is_some());
    }
}
