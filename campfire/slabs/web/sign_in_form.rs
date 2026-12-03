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
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    Form(input): Form<Input>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_lowercase();
    ctx.rate_limit.check_pair(
        &format!("sign_in:ip:{ip}"),
        20,
        &format!("sign_in:email:{email}"),
        10,
        60,
    )?;

    let user: Option<(String, String, String)> =
        sqlx::query_as("SELECT id, password_hash, role FROM users WHERE email = ?")
            .bind(&email)
            .fetch_optional(ctx.db.pool())
            .await?;

    let valid = ctx
        .auth
        .verify_password_constant_time(
            &input.password,
            user.as_ref().map(|(_, hash, _)| hash.as_str()),
        )
        .await?;

    let Some((user_id, _password_hash, role)) = user.filter(|_| valid) else {
        return Ok(maud! { "Invalid email or password." }.into_response());
    };

    let mut tx = ctx.db.begin().await?;
    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user_id, &role, 30)
        .await?;
    tx.commit().await?;

    Ok((jar.add(cookie), htmx::redirect("/")).into_response())
}
