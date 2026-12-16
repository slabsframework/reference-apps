use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/magic-link/consume", handle)
        .name("web.consume_magic_link_form")
        .summary(
            "HTMX form action verifying magic link code, rotating session, and redirecting with flash",
        )
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub email: String,
    #[serde(default)]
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

fn auth_error_response(
    ctx: &AppCtx,
    headers: &HeaderMap,
    status: StatusCode,
    message: &str,
) -> Response {
    if htmx::is_htmx(headers) {
        return (status, maud! { (message) }).into_response();
    }
    (
        status,
        crate::discovered_slabs::_layout::auth(
            ctx,
            "Sign in · Fizzy",
            None,
            maud! {
                section class="fz-panel-centered space-y-4 text-center" {
                    p class="text-sm font-semibold text-destructive" { (message) }
                    a class="fz-btn" href=(crate::routes::boards::show_home()) { "Back to sign in" }
                }
            },
        ),
    )
        .into_response()
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<Input>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_lowercase();
    let code = input.code.trim();
    let mut v = Validate::new();
    v.email("email", &email)
        .required("code", code)
        .max_len("code", code, 32);
    if let Some(name) = input.name.as_deref() {
        v.max_len("name", name.trim(), 120);
    }
    if let Some(acc_name) = input.account_name.as_deref() {
        v.max_len("account_name", acc_name.trim(), 120);
    }
    if !v.is_empty() {
        let partial = maud! {
            div class="space-y-1 text-destructive" {
                (field_error(v.errors(), "email"))
                (field_error(v.errors(), "code"))
                (field_error(v.errors(), "name"))
                (field_error(v.errors(), "account_name"))
            }
        };
        let full_page = crate::discovered_slabs::_layout::auth(
            &ctx,
            "Sign in · Fizzy",
            None,
            maud! {
                section class="fz-panel-centered space-y-4 text-center" {
                    (error_summary(v.errors()))
                    a class="fz-btn" href=(crate::routes::boards::show_home()) { "Back to sign in" }
                }
            },
        );
        return Ok(htmx::form_error_response(&headers, partial, full_page));
    }

    if ctx
        .rate_limit
        .check_in("magic_consume_ip", &ip.to_string(), 20, 300)
        .is_err()
        || ctx
            .rate_limit
            .check_in("magic_consume_email", &email, 10, 300)
            .is_err()
    {
        return Ok(auth_error_response(
            &ctx,
            &headers,
            StatusCode::TOO_MANY_REQUESTS,
            "Too many verification attempts. Wait a few minutes and try again.",
        ));
    }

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
        return Ok(auth_error_response(
            &ctx,
            &headers,
            StatusCode::UNAUTHORIZED,
            "Invalid or expired magic link code.",
        ));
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
                return Ok(auth_error_response(
                    &ctx,
                    &headers,
                    StatusCode::FORBIDDEN,
                    "A valid workspace join code is required to join this workspace.",
                ));
            }
            let matched = existing_accounts.into_iter().find(|(_, stored)| {
                !stored.is_empty() && constant_time_eq(stored.as_bytes(), provided.as_bytes())
            });
            let Some((aid, _)) = matched else {
                return Ok(auth_error_response(
                    &ctx,
                    &headers,
                    StatusCode::FORBIDDEN,
                    "Invalid workspace join code.",
                ));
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

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar.add(cookie),
        crate::routes::boards::show_home(),
        &Flash::success("Signed in to Fizzy."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    #[tokio::test]
    async fn consumes_magic_link_via_form_and_enforces_validation_and_join_code() {
        let app = crate::test_app().await;

        let bad_input = app
            .post_form("/web/magic-link/consume", "email=bad&code=")
            .await;
        assert_eq!(bad_input.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(bad_input.text().contains("data-field-error=\"email\""));
        assert!(bad_input.text().contains("data-field-error=\"code\""));

        let wrong_code = app
            .post_form(
                "/web/magic-link/consume",
                "email=web@example.com&code=ZZZZZZ",
            )
            .await;
        assert_eq!(wrong_code.status, StatusCode::UNAUTHORIZED);
        assert!(!wrong_code.text().contains("<!DOCTYPE html>"));

        let wrong_code_plain = app
            .post_plain_form(
                "/web/magic-link/consume",
                "email=web@example.com&code=ZZZZZZ",
            )
            .await;
        assert_eq!(wrong_code_plain.status, StatusCode::UNAUTHORIZED);
        assert!(wrong_code_plain.text().contains("<!DOCTYPE html>"));
        assert!(wrong_code_plain
            .text()
            .contains("Invalid or expired magic link code."));

        app.post_form("/web/magic-link", "email=web@example.com")
            .await;
        let code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();

        let ok = app
            .post_form(
                "/web/magic-link/consume",
                &format!("email=web%40example.com&code={code}&name=Web+Admin&account_name=Acme"),
            )
            .await;
        ok.assert_status(StatusCode::OK).assert_redirect("/");
        assert!(
            ok.headers.get(axum::http::header::LOCATION).is_none(),
            "an HTMX request must not receive a Location header"
        );
        let combined = ok.cookies();
        assert!(ok.cookie("slabs_flash").is_some(), "flash cookie");
        assert!(ok.session_cookie().is_some(), "session cookie");
        let home_redirect = app.get_with_cookie("/", &combined).await;
        assert_eq!(home_redirect.status, StatusCode::SEE_OTHER);
        let board_url = home_redirect
            .headers
            .get(axum::http::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .expect("board redirect location")
            .to_string();
        let board_page = app.get_with_cookie(&board_url, &combined).await;
        board_page
            .assert_ok()
            .assert_contains("Signed in to Fizzy.");

        // Second user without join_code is blocked with 403
        app.post_form("/web/magic-link", "email=stranger@example.com")
            .await;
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
        let blocked = app
            .post_form(
                "/web/magic-link/consume",
                &format!("email=stranger%40example.com&code={stranger_code}"),
            )
            .await;
        assert_eq!(blocked.status, StatusCode::FORBIDDEN);
    }
}
