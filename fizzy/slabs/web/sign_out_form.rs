use axum::{extract::State, response::Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/sign-out", handle)
        .name("web.sign_out_form")
        .summary("Sign out of the current Fizzy web session and redirect to / with a flash notice")
        .public()
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Response> {
    let removal = ctx.auth.destroy_session(&jar).await?;
    let jar = jar.add(removal);
    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        crate::routes::boards::show_home(),
        &Flash::info("Signed out."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::json;

    #[tokio::test]
    async fn sign_out_form_revokes_session_and_redirects_home() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "signout@example.com" }),
        )
        .await;
        let code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let auth_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "signout@example.com", "code": code, "name": "Sign Out" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();

        let htmx_req = Request::builder()
            .method(Method::POST)
            .uri("/web/sign-out")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("hx-request", "true")
            .header("sec-fetch-site", "same-origin")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();
        let res = app.request(htmx_req).await;
        res.assert_redirect("/");

        let flash_cookie = res
            .headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(|raw| {
                let pair = raw.split(';').next()?;
                pair.starts_with("slabs_flash=").then(|| pair.to_string())
            })
            .expect("flash cookie should be set on sign-out");

        let home = app.get_with_cookie("/", &flash_cookie).await;
        home.assert_ok().assert_contains("Signed out.");

        let after = app.get_with_cookie("/api/boards", &cookie).await;
        assert_eq!(after.status, StatusCode::UNAUTHORIZED);
    }
}
