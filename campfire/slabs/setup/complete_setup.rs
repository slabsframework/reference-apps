use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/setup", handle)
        .name("setup.complete_setup")
        .summary("First-run setup: create account, admin user, default General room, and session in one atomic transaction")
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
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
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
        .password_len("password", &input.password, 8, 128);
    v.finish()?;

    // Pre-check account existence before expensive Argon2id hashing to prevent pre-auth CPU DoS.
    let precheck_existing: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM accounts")
        .fetch_one(ctx.db.reader())
        .await?;
    if precheck_existing.0 > 0 {
        return Err(SlabError::conflict(
            "workspace setup has already been completed",
        ));
    }

    let password_hash = ctx.auth.hash_password(&input.password).await?;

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

        let audits = app.audit_entries(10).await;
        assert!(audits.iter().any(|entry| {
            entry.action == "workspace.setup"
                && entry.target_type == "account"
                && entry.target_id == body["account_id"].as_str().unwrap()
        }));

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

    #[tokio::test]
    async fn concurrent_api_and_web_setup_creates_only_one_account() {
        let app = crate::test_app().await;

        let api_payload = json!({
            "account_name": "API Corp",
            "admin_name": "Alice",
            "admin_handle": "alice",
            "admin_email": "alice@example.com",
            "password": "super-secret-password"
        });
        let api_fut = app.post_json("/api/setup", &api_payload);
        let web_fut = app.post_form(
            "/web/setup",
            "account_name=Web+Corp&admin_name=Bob&admin_handle=bob&admin_email=bob%40example.com&password=super-secret-password",
        );

        let (api_res, web_res) = tokio::join!(api_fut, web_fut);

        let web_redirect = web_res
            .headers
            .get("hx-redirect")
            .and_then(|v| v.to_str().ok());
        match api_res.status {
            StatusCode::CREATED => {
                assert_eq!(web_res.status, StatusCode::OK);
                assert_eq!(web_redirect, Some("/"));
            }
            StatusCode::CONFLICT => {
                assert_eq!(web_res.status, StatusCode::OK);
                assert!(web_redirect.is_some_and(|r| r.starts_with("/rooms/rm_")));
            }
            other => panic!("unexpected /api/setup status during concurrent race: {other}"),
        }

        let (accounts,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM accounts")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        let (users,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        let (rooms,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM rooms")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(accounts, 1);
        assert_eq!(users, 1);
        assert_eq!(rooms, 1);
        assert_eq!(
            app.audit_entries(10)
                .await
                .iter()
                .filter(|e| e.action == "workspace.setup")
                .count(),
            1
        );
    }
}
