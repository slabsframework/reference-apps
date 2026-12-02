use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Form,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/sign-up", handle)
        .name("web.sign_up_form")
        .summary("HTMX form handler for joining a Campfire workspace with a join code")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub join_code: String,
    pub name: String,
    pub handle: String,
    pub email: String,
    pub password: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Form(input): Form<Input>,
) -> SlabResult<Response> {
    let name = input.name.trim();
    let handle = input.handle.trim().trim_start_matches('@').to_lowercase();
    let email = input.email.trim().to_lowercase();
    if name.is_empty() || handle.is_empty() || !email.contains('@') || input.password.len() < 8 {
        return Ok(maud! { "Invalid sign-up details (password min 8 chars)." }.into_response());
    }

    let password_hash = ctx.auth.hash_password(&input.password)?;
    let mut tx = ctx.db.begin().await?;

    let account: Option<(String, String)> =
        sqlx::query_as("SELECT id, name FROM accounts WHERE join_code = ?")
            .bind(input.join_code.trim())
            .fetch_optional(&mut *tx)
            .await?;

    let Some((account_id, account_name)) = account else {
        return Ok(maud! { "Invalid workspace join code." }.into_response());
    };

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
        .create_session_in_tx(&mut tx, &user_id, "member", 30)
        .await?;
    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "send_welcome_email",
            json!({ "user_id": user_id, "account_name": account_name }),
        )
        .await?;
    tx.commit().await?;

    Ok((jar.add(cookie), htmx::redirect("/")).into_response())
}
