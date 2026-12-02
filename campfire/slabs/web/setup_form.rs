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
    jar: CookieJar,
    Form(input): Form<Input>,
) -> SlabResult<Response> {
    let account_name = input.account_name.trim();
    let admin_name = input.admin_name.trim();
    let admin_handle = input
        .admin_handle
        .trim()
        .trim_start_matches('@')
        .to_lowercase();
    let admin_email = input.admin_email.trim().to_lowercase();

    if account_name.is_empty() || admin_name.is_empty() || input.password.len() < 8 {
        return Ok(maud! { "Please fill all fields (password min 8 characters)." }.into_response());
    }

    let password_hash = ctx.auth.hash_password(&input.password)?;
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
        .create_session_in_tx(&mut tx, &admin_id, "admin", 30)
        .await?;
    tx.commit().await?;

    Ok((
        jar.add(cookie),
        htmx::redirect(&format!("/rooms/{room_id}")),
    )
        .into_response())
}
