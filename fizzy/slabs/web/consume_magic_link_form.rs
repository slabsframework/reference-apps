use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Form,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/magic-link/consume", handle)
        .name("web.consume_magic_link_form")
        .summary("HTMX form action verifying magic link code, rotating session, and redirecting via HX-Redirect")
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
    Form(input): Form<Input>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_lowercase();
    let code = input.code.trim();
    if email.is_empty() || email.len() > 254 || !email.contains('@') || code.is_empty() {
        return Ok((
            StatusCode::BAD_REQUEST,
            maud! { "Please provide your email address and 6-character code." },
        )
            .into_response());
    }

    if let Some(name) = input.name.as_deref() {
        if name.trim().len() > 120 {
            return Err(SlabError::validation(
                "name",
                "must be at most 120 characters",
            ));
        }
    }
    if let Some(acc_name) = input.account_name.as_deref() {
        if acc_name.trim().len() > 120 {
            return Err(SlabError::validation(
                "account_name",
                "must be at most 120 characters",
            ));
        }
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
        .fetch_optional(ctx.db.reader())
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
        return Ok((
            StatusCode::UNAUTHORIZED,
            maud! { "Invalid or expired magic link code." },
        )
            .into_response());
    };

    let mut tx = ctx.db.begin().await?;
    let existing: Option<(String, String)> =
        sqlx::query_as("SELECT id, role FROM users WHERE email = ?")
            .bind(&consumed.email)
            .fetch_optional(&mut *tx)
            .await?;

    let (user_id, role) = if let Some((uid, role)) = existing {
        (uid, role)
    } else {
        let existing_accounts: Vec<(String, String)> =
            // slabs:allow-scan: accounts is a small singleton workspace table
            sqlx::query_as("SELECT id, join_code FROM accounts")
                .fetch_all(&mut *tx)
                .await?;

        let (account_id, role, first_acc) = if existing_accounts.is_empty() {
            let aid = id::new("acc");
            let generated_join_code = id::new("join");
            let acc_name = input
                .account_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Fizzy Workspace");
            sqlx::query("INSERT INTO accounts (id, name, join_code) VALUES (?, ?, ?)")
                .bind(&aid)
                .bind(acc_name)
                .bind(&generated_join_code)
                .execute(&mut *tx)
                .await?;
            (aid, "admin".to_string(), true)
        } else {
            let provided = input.join_code.as_deref().map(str::trim).unwrap_or("");
            if provided.is_empty() {
                return Ok((
                    StatusCode::FORBIDDEN,
                    maud! { "A valid workspace join code is required to join this workspace." },
                )
                    .into_response());
            }
            let matched = existing_accounts.into_iter().find(|(_, stored)| {
                !stored.is_empty() && constant_time_eq(stored.as_bytes(), provided.as_bytes())
            });
            let Some((aid, _)) = matched else {
                return Ok((
                    StatusCode::FORBIDDEN,
                    maud! { "Invalid workspace join code." },
                )
                    .into_response());
            };
            (aid, "member".to_string(), false)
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
        let handle_taken: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM users WHERE handle = ?")
            .bind(&base_handle)
            .fetch_optional(&mut *tx)
            .await?;
        let handle = if handle_taken.is_some() {
            let suffix = &id::new("u")[2..8];
            format!("{base_handle}_{suffix}")
        } else {
            base_handle
        };

        let display = input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&handle);
        let uid = id::new("usr");

        sqlx::query(
            "INSERT INTO users (id, account_id, handle, name, email, role) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&uid)
        .bind(&account_id)
        .bind(&handle)
        .bind(display)
        .bind(&consumed.email)
        .bind(&role)
        .execute(&mut *tx)
        .await?;

        if first_acc {
            let board_id = id::new("brd");
            sqlx::query(
                "INSERT INTO boards (id, account_id, creator_id, name, all_access) VALUES (?, ?, ?, 'Product', 1)",
            )
            .bind(&board_id)
            .bind(&account_id)
            .bind(&uid)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "INSERT INTO accesses (id, account_id, board_id, user_id, involvement) VALUES (?, ?, ?, ?, 'watching')",
            )
            .bind(id::new("acs"))
            .bind(&account_id)
            .bind(&board_id)
            .bind(&uid)
            .execute(&mut *tx)
            .await?;

            for (pos, (cname, color)) in [
                ("Up Next", "#3b82f6"),
                ("In Progress", "#f59e0b"),
                ("Review", "#8b5cf6"),
            ]
            .into_iter()
            .enumerate()
            {
                sqlx::query(
                    "INSERT INTO columns (id, account_id, board_id, name, color, position) VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(id::new("col"))
                .bind(&account_id)
                .bind(&board_id)
                .bind(cname)
                .bind(color)
                .bind(pos as i64)
                .execute(&mut *tx)
                .await?;
            }
        } else {
            let open_boards: Vec<(String,)> =
                sqlx::query_as("SELECT id FROM boards WHERE account_id = ? AND all_access = 1")
                    .bind(&account_id)
                    .fetch_all(&mut *tx)
                    .await?;
            for (board_id,) in open_boards {
                sqlx::query(
                    "INSERT OR IGNORE INTO accesses (id, account_id, board_id, user_id, involvement) VALUES (?, ?, ?, ?, 'watching')",
                )
                .bind(id::new("acs"))
                .bind(&account_id)
                .bind(&board_id)
                .bind(&uid)
                .execute(&mut *tx)
                .await?;
            }
        }

        (uid, role)
    };

    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user_id, &role, 30)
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

    async fn post_form(
        app: &slabs::test::TestApp,
        uri: &str,
        body: &str,
    ) -> slabs::test::TestResponse {
        let req = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("hx-request", "true")
            .body(Body::from(body.to_string()))
            .unwrap();
        app.request(req).await
    }

    #[tokio::test]
    async fn consumes_magic_link_via_form_and_enforces_validation_and_join_code() {
        let app = crate::test_app().await;

        let bad_input = post_form(&app, "/web/magic-link/consume", "email=bad&code=").await;
        assert_eq!(bad_input.status, StatusCode::BAD_REQUEST);

        let wrong_code = post_form(
            &app,
            "/web/magic-link/consume",
            "email=web@example.com&code=ZZZZZZ",
        )
        .await;
        assert_eq!(wrong_code.status, StatusCode::UNAUTHORIZED);

        post_form(&app, "/web/magic-link", "email=web@example.com").await;
        let code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();

        let ok = post_form(
            &app,
            "/web/magic-link/consume",
            &format!("email=web%40example.com&code={code}&name=Web+Admin&account_name=Acme"),
        )
        .await;
        assert_eq!(ok.status, StatusCode::OK);
        assert!(ok.session_cookie().is_some());
        assert_eq!(ok.headers.get("hx-redirect").unwrap(), "/");

        // Second user without join_code is blocked with 403
        post_form(&app, "/web/magic-link", "email=stranger@example.com").await;
        let stranger_code = app
            .sent_emails()
            .await
            .into_iter()
            .find(|e| e.to_addr == "stranger@example.com")
            .unwrap()
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let blocked = post_form(
            &app,
            "/web/magic-link/consume",
            &format!("email=stranger%40example.com&code={stranger_code}"),
        )
        .await;
        assert_eq!(blocked.status, StatusCode::FORBIDDEN);
    }
}
