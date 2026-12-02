use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Form,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/magic-link/consume", handle)
        .name("web.consume_magic_link_form")
        .summary("HTMX form action verifying magic link code and redirecting via HX-Redirect")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub code: String,
    pub name: Option<String>,
    pub account_name: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Form(input): Form<Input>,
) -> SlabResult<Response> {
    let Ok(consumed) = ctx.auth.consume_magic_link(&input.code).await else {
        return Ok(maud! { "Invalid or expired magic link code." }.into_response());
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
        let existing_acc: Option<(String,)> = sqlx::query_as("SELECT id FROM accounts LIMIT 1")
            .fetch_optional(&mut *tx)
            .await?;

        let (account_id, role, first_acc) = if let Some((aid,)) = existing_acc {
            (aid, "member".to_string(), false)
        } else {
            let aid = id::new("acc");
            let acc_name = input
                .account_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Fizzy Workspace");
            sqlx::query("INSERT INTO accounts (id, name) VALUES (?, ?)")
                .bind(&aid)
                .bind(acc_name)
                .execute(&mut *tx)
                .await?;
            (aid, "admin".to_string(), true)
        };

        let handle: String = consumed
            .email
            .split('@')
            .next()
            .unwrap_or("user")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<String>()
            .to_lowercase();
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
        }

        (uid, role)
    };

    let (_session, cookie) = ctx
        .auth
        .create_session_in_tx(&mut tx, &user_id, &role, 30)
        .await?;
    tx.commit().await?;

    Ok((jar.add(cookie), htmx::redirect("/")).into_response())
}
