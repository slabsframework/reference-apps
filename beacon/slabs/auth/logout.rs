use axum::{
    extract::State,
    http::{HeaderMap, Method},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/logout", handle)
        .name("auth.logout")
        .summary("Revoke the current session and return to the status page")
}

#[derive(Debug, Deserialize)]
struct LogoutInput {
    #[serde(default)]
    csrf_token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<LogoutInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    html::verify_action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        crate::routes::auth::logout(),
        &input.csrf_token,
    )?;

    let clear_cookie = ctx.auth.destroy_session(&jar).await?;
    let jar = jar.add(clear_cookie);
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_status(),
        &Flash::info("Signed out."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::Method;
    use slabs::prelude::html;

    #[tokio::test]
    async fn revokes_session_and_redirects_to_status_page() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let (session_id,): (String,) =
            sqlx::query_as("SELECT id FROM slabs_sessions WHERE user_id = 'usr_1' LIMIT 1")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let token = html::action_token(&app.ctx.auth, &session_id, &Method::POST, "/logout");
        app.post_plain_form_with_cookie("/logout", &cookie, &format!("csrf_token={token}"))
            .await
            .assert_redirect("/");
    }
}
