use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/auth/magic-link/consume", handle)
        .name("auth.consume_magic_link")
        .summary("Consume a 6-character magic link code bound to email & purpose, provisioning workspace/user and rotating session")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub email: String,
    pub code: String,
    pub name: Option<String>,
    pub account_name: Option<String>,
    pub join_code: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub user_id: String,
    pub account_id: String,
    pub handle: String,
    pub name: String,
    pub email: String,
    pub role: String,
    pub default_board_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub join_code: Option<String>,
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
    let email = input.email.trim().to_lowercase();
    let code = input.code.trim();
    let mut v = Validate::new();
    v.required("email", &email)
        .max_len("email", &email, 254)
        .required("code", code)
        .max_len("code", code, 32);
    if let Some(name) = input.name.as_deref() {
        v.max_len("name", name.trim(), 120);
    }
    if let Some(acc_name) = input.account_name.as_deref() {
        v.max_len("account_name", acc_name.trim(), 120);
    }
    v.finish()?;

    if !email.contains('@') {
        return Err(SlabError::validation(
            "email",
            "must be a valid email address",
        ));
    }

    ctx.rate_limit.check_pair(
        &format!("magic_consume:ip:{ip}"),
        20,
        &format!("magic_consume:email:{email}"),
        10,
        300,
    )?;

    let user_exists: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(ctx.db.pool())
        .await?;
    let expected_purpose = if user_exists.is_some() {
        "sign_in"
    } else {
        "sign_up"
    };

    let Some(consumed) = ctx
        .auth
        .consume_magic_link(&email, expected_purpose, code)
        .await?
    else {
        return Err(SlabError::unauthorized(
            "invalid or expired magic link code",
        ));
    };

    let mut tx = ctx.db.begin().await?;

    let existing_user: Option<(String, String, String, String, String)> =
        sqlx::query_as("SELECT id, account_id, handle, name, role FROM users WHERE email = ?")
            .bind(&consumed.email)
            .fetch_optional(&mut *tx)
            .await?;

    let (user_id, account_id, handle, name, role, default_board_id, created_join_code) =
        if let Some((uid, acc_id, handle, name, role)) = existing_user {
            (uid, acc_id, handle, name, role, None, None)
        } else {
            // Bootstrap the first Fizzy workspace or require a valid join_code for an existing workspace
            let existing_accounts: Vec<(String, String)> =
                // slabs:allow-scan: accounts is a small singleton workspace table
                sqlx::query_as("SELECT id, join_code FROM accounts")
                    .fetch_all(&mut *tx)
                    .await?;

            let (account_id, role, is_first_account, created_join_code) = if existing_accounts
                .is_empty()
            {
                let acc_id = id::new("acc");
                let generated_join_code = id::new("join");
                let acc_name = input
                    .account_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Fizzy Workspace");
                sqlx::query("INSERT INTO accounts (id, name, join_code) VALUES (?, ?, ?)")
                    .bind(&acc_id)
                    .bind(acc_name)
                    .bind(&generated_join_code)
                    .execute(&mut *tx)
                    .await?;
                (acc_id, "admin".to_string(), true, Some(generated_join_code))
            } else {
                let provided = input.join_code.as_deref().map(str::trim).unwrap_or("");
                if provided.is_empty() {
                    return Err(SlabError::forbidden(
                        "a valid workspace join code is required to join an existing workspace",
                    ));
                }
                let matched = existing_accounts.into_iter().find(|(_, stored)| {
                    !stored.is_empty() && constant_time_eq(stored.as_bytes(), provided.as_bytes())
                });
                let Some((acc_id, _)) = matched else {
                    return Err(SlabError::forbidden("invalid workspace join code"));
                };
                (acc_id, "member".to_string(), false, None)
            };

            let derived_handle: String = consumed
                .email
                .split('@')
                .next()
                .unwrap_or("user")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .take(40)
                .collect::<String>()
                .to_lowercase();
            let base_handle = if derived_handle.is_empty() {
                id::new("u")
            } else {
                derived_handle
            };
            let handle_taken: Option<(i64,)> =
                sqlx::query_as("SELECT 1 FROM users WHERE handle = ?")
                    .bind(&base_handle)
                    .fetch_optional(&mut *tx)
                    .await?;
            let handle = if handle_taken.is_some() {
                let suffix = &id::new("u")[2..8];
                format!("{base_handle}_{suffix}")
            } else {
                base_handle
            };

            let display_name = input
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&handle)
                .to_string();

            let user_id = id::new("usr");
            sqlx::query(
                "INSERT INTO users (id, account_id, handle, name, email, role)
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(&user_id)
            .bind(&account_id)
            .bind(&handle)
            .bind(&display_name)
            .bind(&consumed.email)
            .bind(&role)
            .execute(&mut *tx)
            .await?;

            let mut created_board_id = None;
            if is_first_account {
                let board_id = id::new("brd");
                sqlx::query(
                    "INSERT INTO boards (id, account_id, creator_id, name, all_access)
                     VALUES (?, ?, ?, 'Product', 1)",
                )
                .bind(&board_id)
                .bind(&account_id)
                .bind(&user_id)
                .execute(&mut *tx)
                .await?;

                let access_id = id::new("acs");
                sqlx::query(
                    "INSERT INTO accesses (id, account_id, board_id, user_id, involvement)
                     VALUES (?, ?, ?, ?, 'watching')",
                )
                .bind(&access_id)
                .bind(&account_id)
                .bind(&board_id)
                .bind(&user_id)
                .execute(&mut *tx)
                .await?;

                for (pos, (col_name, color)) in [
                    ("Up Next", "#3b82f6"),
                    ("In Progress", "#f59e0b"),
                    ("Review", "#8b5cf6"),
                ]
                .into_iter()
                .enumerate()
                {
                    let col_id = id::new("col");
                    sqlx::query(
                        "INSERT INTO columns (id, account_id, board_id, name, color, position)
                         VALUES (?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&col_id)
                    .bind(&account_id)
                    .bind(&board_id)
                    .bind(col_name)
                    .bind(color)
                    .bind(pos as i64)
                    .execute(&mut *tx)
                    .await?;
                }
                created_board_id = Some(board_id);
            } else {
                // Grant access to all `all_access` boards in the account
                let open_boards: Vec<(String,)> =
                    sqlx::query_as("SELECT id FROM boards WHERE account_id = ? AND all_access = 1")
                        .bind(&account_id)
                        .fetch_all(&mut *tx)
                        .await?;
                for (board_id,) in open_boards {
                    let access_id = id::new("acs");
                    sqlx::query(
                    "INSERT OR IGNORE INTO accesses (id, account_id, board_id, user_id, involvement)
                     VALUES (?, ?, ?, ?, 'watching')",
                )
                .bind(&access_id)
                .bind(&account_id)
                .bind(&board_id)
                .bind(&user_id)
                .execute(&mut *tx)
                .await?;
                }
            }

            (
                user_id,
                account_id,
                handle,
                display_name,
                role,
                created_board_id,
                created_join_code,
            )
        };

    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user_id, &role, 30)
        .await?;

    tx.commit().await?;

    Ok((
        StatusCode::OK,
        jar.add(cookie),
        Json(Output {
            user_id,
            account_id,
            handle,
            name,
            email: consumed.email,
            role,
            default_board_id,
            join_code: created_join_code,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn magic_link_is_single_use_bootstraps_workspace_and_requires_join_code_for_strangers() {
        let app = crate::test_app().await;

        let req_res = app
            .post_json(
                "/api/auth/magic-link",
                &json!({ "email": "dhh@37signals.com" }),
            )
            .await;
        assert_eq!(req_res.status, StatusCode::CREATED);

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        let code = emails[0]
            .subject
            .rsplit(": ")
            .next()
            .expect("magic code in subject")
            .to_string();

        // Wrong email bound to the code must fail
        let wrong_email = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "other@37signals.com", "code": code }),
            )
            .await;
        assert_eq!(wrong_email.status, StatusCode::UNAUTHORIZED);

        let consume = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({
                    "email": "dhh@37signals.com",
                    "code": code,
                    "name": "David",
                    "account_name": "37signals"
                }),
            )
            .await;
        assert_eq!(consume.status, StatusCode::OK);
        assert!(consume.session_cookie().is_some());
        let body: Value = consume.json();
        assert_eq!(body["role"], "admin");
        assert!(body["default_board_id"]
            .as_str()
            .unwrap()
            .starts_with("brd_"));
        let join_code = body["join_code"].as_str().unwrap().to_string();
        assert!(join_code.starts_with("join_"));

        // Reusing the same magic link code must fail
        let replay = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "dhh@37signals.com", "code": code }),
            )
            .await;
        assert_eq!(replay.status, StatusCode::UNAUTHORIZED);

        // Stranger without join_code cannot self-register into existing private workspace
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "stranger@evil.example" }),
        )
        .await;
        let stranger_code = app
            .sent_emails()
            .await
            .into_iter()
            .find(|e| e.to_addr == "stranger@evil.example")
            .unwrap()
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let blocked = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "stranger@evil.example", "code": stranger_code }),
            )
            .await;
        assert_eq!(blocked.status, StatusCode::FORBIDDEN);

        // Invited teammate with valid join_code (and colliding handle prefix "dhh") succeeds with deduplicated handle
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "dhh@otherdomain.example" }),
        )
        .await;
        let mate_code = app
            .sent_emails()
            .await
            .into_iter()
            .find(|e| e.to_addr == "dhh@otherdomain.example")
            .unwrap()
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let joined = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({
                    "email": "dhh@otherdomain.example",
                    "code": mate_code,
                    "name": "Other David",
                    "join_code": join_code
                }),
            )
            .await;
        assert_eq!(joined.status, StatusCode::OK);
        let mate_body: Value = joined.json();
        assert_eq!(mate_body["role"], "member");
        assert_ne!(mate_body["handle"], "dhh");
        assert!(mate_body["handle"].as_str().unwrap().starts_with("dhh_"));
    }
}
