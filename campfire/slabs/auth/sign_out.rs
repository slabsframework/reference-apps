use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde_json::{json, Value};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/auth/sign-out", handle)
        .name("auth.sign_out")
        .summary("Revoke current DB session and clear the session cookie")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
) -> SlabResult<(StatusCode, CookieJar, Json<Value>)> {
    let removal_cookie = ctx.auth.destroy_session(&jar).await?;
    Ok((
        StatusCode::OK,
        jar.add(removal_cookie),
        Json(json!({ "ok": true })),
    ))
}
