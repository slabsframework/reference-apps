use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;
use std::collections::BTreeMap;

use crate::discovered_slabs::_layout;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/setup", handle)
        .name("web.setup_form")
        .summary("HTMX form handler for first-run Campfire setup")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub account_name: String,
    #[serde(default)]
    pub admin_name: String,
    #[serde(default)]
    pub admin_handle: String,
    #[serde(default)]
    pub admin_email: String,
    #[serde(default)]
    pub password: String,
}

fn render_setup_error(
    ctx: &AppCtx,
    headers: &HeaderMap,
    errors: &BTreeMap<String, Vec<String>>,
) -> Response {
    let partial = maud! {
        div class="space-y-1.5 text-left" {
            (error_summary(errors))
            (field_error(errors, "account_name"))
            (field_error(errors, "admin_name"))
            (field_error(errors, "admin_handle"))
            (field_error(errors, "admin_email"))
            (field_error(errors, "password"))
        }
    };
    let full_page = _layout::auth(
        ctx,
        "Setup · Campfire",
        None,
        maud! {
            section class="cf-panel cf-shadow space-y-4" {
                h1 class="cf-auth-title" { "Fix workspace setup details" }
                (partial)
                div class="pt-2" {
                    a class="cf-btn w-full" href=(crate::routes::rooms::show_home()) { "Back to setup" }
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
    crate::discovered_slabs::_limits::check_setup(&ctx, &ip)?;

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
        .password_len(
            "password",
            &input.password,
            8,
            ctx.auth.max_password_chars(),
        );
    if !v.is_empty() {
        return Ok(render_setup_error(&ctx, &headers, v.errors()));
    }

    // Pre-check account existence before expensive Argon2id hashing to prevent pre-auth CPU DoS.
    let (precheck_existing,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM accounts")
        .fetch_one(ctx.db.reader())
        .await?;
    if precheck_existing > 0 {
        return Ok(htmx::flash_redirect_for(
            &ctx.auth,
            &headers,
            jar,
            crate::routes::rooms::show_home(),
            &Flash::info("Workspace setup is already complete."),
        ));
    }

    let password_hash = ctx.auth.hash_password(&input.password).await?;
    let mut tx = ctx.db.begin().await?;

    let (existing,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM accounts")
        .fetch_one(&mut *tx)
        .await?;
    if existing > 0 {
        return Ok(htmx::flash_redirect_for(
            &ctx.auth,
            &headers,
            jar,
            crate::routes::rooms::show_home(),
            &Flash::info("Workspace setup is already complete."),
        ));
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

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&admin_id),
            "workspace.setup",
            "account",
            &account_id,
            &json!({
                "account_name": account_name,
                "admin_handle": admin_handle,
                "general_room_id": room_id,
            }),
        )
        .await?;

    tx.commit().await?;

    Ok(htmx::flash_redirect_for(
        &ctx.auth,
        &headers,
        jar.add(cookie),
        &crate::routes::rooms::show_room(&room_id),
        &Flash::success(format!("Workspace {account_name} is ready.")),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};

    #[tokio::test]
    async fn setup_form_validates_creates_workspace_and_redirects_on_repeat() {
        let app = crate::test_app().await;

        let invalid = app
            .post_form(
                "/web/setup",
                "account_name=Acme&admin_name=Alice&admin_handle=alice&admin_email=bad-email&password=short",
            )
            .await;
        assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(invalid.text().contains("data-form-errors=\"true\""));
        assert!(invalid.text().contains("data-field-error=\"password\""));
        assert!(invalid.session_cookie().is_none());

        let invalid_plain = app
            .post_plain_form(
                "/web/setup",
                "account_name=Acme&admin_name=Alice&admin_handle=alice&admin_email=bad-email&password=short",
            )
            .await;
        assert_eq!(invalid_plain.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(invalid_plain.text().contains("<!DOCTYPE html>"));

        let ok = app
            .post_form(
                "/web/setup",
                "account_name=Acme&admin_name=Alice&admin_handle=%40Alice&admin_email=alice%40example.com&password=password123",
            )
            .await;
        assert_eq!(ok.status, StatusCode::OK);
        let cookie = ok.session_cookie().expect("expected session cookie");
        let redirect = ok
            .headers
            .get("hx-redirect")
            .and_then(|v| v.to_str().ok())
            .unwrap();
        assert!(redirect.starts_with("/rooms/rm_"));
        assert!(ok.headers.get(header::LOCATION).is_none());

        let me = app.get_with_cookie("/api/auth/me", &cookie).await;
        assert_eq!(me.status, StatusCode::OK);

        // Repeat setup redirects home without creating a second account
        let repeat = app
            .post_form(
                "/web/setup",
                "account_name=Second&admin_name=Bob&admin_handle=bob&admin_email=bob%40example.com&password=password123",
            )
            .await;
        assert_eq!(repeat.status, StatusCode::OK);
        assert_eq!(
            repeat
                .headers
                .get("hx-redirect")
                .and_then(|v| v.to_str().ok()),
            Some("/")
        );
        assert!(repeat.headers.get(header::LOCATION).is_none());

        // Without HTMX the same repeat answers with a 303 and Location.
        let repeat_plain = app
            .post_plain_form(
                "/web/setup",
                "account_name=Third&admin_name=Cy&admin_handle=cy&admin_email=cy%40example.com&password=password123",
            )
            .await;
        assert_eq!(repeat_plain.status, StatusCode::SEE_OTHER);
        assert_eq!(
            repeat_plain
                .headers
                .get(header::LOCATION)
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
