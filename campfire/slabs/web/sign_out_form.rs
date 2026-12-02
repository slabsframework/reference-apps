use axum::{
    extract::State,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/sign-out", handle)
        .name("web.sign_out_form")
        .summary("HTMX sign-out action redirecting back to /")
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Response> {
    let removal = ctx.auth.destroy_session(&jar).await?;
    Ok((jar.add(removal), htmx::redirect("/")).into_response())
}
