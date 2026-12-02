use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Form,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/sign-in", handle)
        .name("web.sign_in_form")
        .summary("HTMX form handler for signing into Campfire")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub email: String,
    pub password: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Form(input): Form<Input>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_lowercase();
    let user: Option<(String, String, String)> =
        sqlx::query_as("SELECT id, password_hash, role FROM users WHERE email = ?")
            .bind(&email)
            .fetch_optional(ctx.db.pool())
            .await?;

    let Some((user_id, password_hash, role)) = user else {
        return Ok(maud! { "Invalid email or password." }.into_response());
    };

    if !ctx.auth.verify_password(&input.password, &password_hash) {
        return Ok(maud! { "Invalid email or password." }.into_response());
    }

    let (_session, cookie) = ctx.auth.create_session(&user_id, &role, 30).await?;
    Ok((jar.add(cookie), htmx::redirect("/")).into_response())
}
