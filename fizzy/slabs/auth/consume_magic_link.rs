use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/auth/magic-link/consume", handle)
        .name("auth.consume_magic_link")
        .summary("Consume a 6-character magic link code, provisioning account/user on first sign-up and issuing a session cookie")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub code: String,
    pub name: Option<String>,
    pub account_name: Option<String>,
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
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
    let consumed = ctx.auth.consume_magic_link(&input.code).await?;

    let mut tx = ctx.db.begin().await?;

    let existing_user: Option<(String, String, String, String, String)> =
        sqlx::query_as("SELECT id, account_id, handle, name, role FROM users WHERE email = ?")
            .bind(&consumed.email)
            .fetch_optional(&mut *tx)
            .await?;

    let (user_id, account_id, handle, name, role, default_board_id) = if let Some((
        uid,
        acc_id,
        handle,
        name,
        role,
    )) = existing_user
    {
        (uid, acc_id, handle, name, role, None)
    } else {
        // Join existing account or bootstrap the first Fizzy account + default Kanban board
        let existing_account: Option<(String,)> = sqlx::query_as("SELECT id FROM accounts LIMIT 1")
            .fetch_optional(&mut *tx)
            .await?;

        let (account_id, role, is_first_account) = if let Some((acc_id,)) = existing_account {
            (acc_id, "member".to_string(), false)
        } else {
            let acc_id = id::new("acc");
            let acc_name = input
                .account_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Fizzy Workspace");
            sqlx::query("INSERT INTO accounts (id, name) VALUES (?, ?)")
                .bind(&acc_id)
                .bind(acc_name)
                .execute(&mut *tx)
                .await?;
            (acc_id, "admin".to_string(), true)
        };

        let derived_handle: String = consumed
            .email
            .split('@')
            .next()
            .unwrap_or("user")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<String>()
            .to_lowercase();
        let handle = if derived_handle.is_empty() {
            id::new("u")
        } else {
            derived_handle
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
        )
    };

    let (_session, cookie) = ctx
        .auth
        .create_session_in_tx(&mut tx, &user_id, &role, 30)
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
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn magic_link_is_single_use_and_bootstraps_workspace() {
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

        let consume = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({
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

        // Reusing the same magic link code must fail
        let replay = app
            .post_json("/api/auth/magic-link/consume", &json!({ "code": code }))
            .await;
        assert_eq!(replay.status, StatusCode::UNAUTHORIZED);
    }
}
