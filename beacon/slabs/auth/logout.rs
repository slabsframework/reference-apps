use axum::{
    extract::State,
    http::{HeaderMap, Method, Uri},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::clear_org_cookie;

pub fn slab() -> SlabDef {
    SlabDef::post("/logout", handle)
        .name("auth.logout")
        .summary("Sign out and revoke the active browser session")
}

#[derive(Debug, Deserialize)]
struct LogoutForm {
    #[serde(default)]
    csrf_token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    uri: Uri,
    jar: CookieJar,
    SlabForm(input): SlabForm<LogoutForm>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    html::verify_action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        uri.path(),
        &input.csrf_token,
    )?;

    let cleared = ctx.auth.destroy_session(&jar).await?;
    let jar = jar.add(cleared).add(clear_org_cookie(&ctx));

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_home(),
        &Flash::info("Signed out."),
    ))
}

#[cfg(test)]
mod tests {
    use axum_extra::extract::CookieJar;
    use slabs::prelude::*;

    #[tokio::test]
    async fn requires_valid_csrf_token_and_clears_session_on_logout() {
        let app = crate::test_app().await;

        let (session, cookie) = app
            .ctx
            .auth
            .create_session("usr_logout", "member", 7)
            .await
            .unwrap();
        let cookie_hdr = format!("{}={}", cookie.name(), cookie.value());

        app.post_form_with_cookie("/logout", &cookie_hdr, "csrf_token=invalid")
            .await
            .assert_forbidden();

        app.post_form_with_cookie("/logout", &cookie_hdr, "")
            .await
            .assert_forbidden();

        let token = html::action_token(
            &app.ctx.auth,
            &session.id,
            &axum::http::Method::POST,
            "/logout",
        );
        let ok = app
            .post_form_with_cookie("/logout", &cookie_hdr, &format!("csrf_token={token}"))
            .await;
        ok.assert_redirect("/");
        assert!(ok.session_cookie().is_none());

        let old_jar = CookieJar::new().add(cookie);
        assert!(app
            .ctx
            .auth
            .optional_session(&old_jar)
            .await
            .unwrap()
            .is_none());
    }
}
