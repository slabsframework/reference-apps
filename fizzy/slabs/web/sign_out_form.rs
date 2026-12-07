use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/sign-out", handle)
        .name("web.sign_out_form")
        .summary("Sign out of the current Fizzy web session and redirect to / with a flash notice")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
) -> SlabResult<Response> {
    let removal = ctx.auth.destroy_session(&jar).await?;
    let jar = jar.add(removal);
    Ok(htmx::flash_redirect_for(
        &ctx.auth,
        &headers,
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
        res.assert_status(StatusCode::OK).assert_redirect("/");
        assert!(
            res.headers.get(header::LOCATION).is_none(),
            "an HTMX request must not receive a Location header"
        );

        let flash_cookie = res
            .cookie("slabs_flash")
            .expect("flash cookie should be set on sign-out");

        let home = app.get_with_cookie("/", &flash_cookie).await;
        home.assert_ok().assert_contains("Signed out.");

        let after = app.get_with_cookie("/api/boards", &cookie).await;
        assert_eq!(after.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn sign_out_form_without_htmx_redirects_with_see_other() {
        let app = crate::test_app().await;

        let plain_req = Request::builder()
            .method(Method::POST)
            .uri("/web/sign-out")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::empty())
            .unwrap();
        let res = app.request(plain_req).await;

        res.assert_status(StatusCode::SEE_OTHER)
            .assert_redirect("/");
        assert!(res.cookie("slabs_flash").is_some(), "flash cookie");
    }
}
