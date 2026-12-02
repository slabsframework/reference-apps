use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Form,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/rooms", handle)
        .name("web.create_room_form")
        .summary("HTMX form action creating a new room, setting a signed flash cookie, and redirecting via HX-Redirect")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub name: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Form(input): Form<Input>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let name = input.name.trim();
    if name.is_empty() {
        return Err(SlabError::validation("name", "room name cannot be empty"));
    }

    let mut tx = ctx.db.begin().await?;
    let (account_id,): (String,) = sqlx::query_as("SELECT account_id FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_one(&mut *tx)
        .await?;

    let room_id = id::new("rm");
    sqlx::query(
        "INSERT INTO rooms (id, account_id, name, kind, creator_id) VALUES (?, ?, ?, 'open', ?)",
    )
    .bind(&room_id)
    .bind(&account_id)
    .bind(name)
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO memberships (id, room_id, user_id, involvement) VALUES (?, ?, ?, 'everything')",
    )
    .bind(id::new("mem"))
    .bind(&room_id)
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let jar = htmx::set_flash(
        &ctx.auth,
        jar,
        &Flash::success(format!("Created room #{name}.")),
    );
    Ok((jar, htmx::redirect(&format!("/rooms/{room_id}"))).into_response())
}
