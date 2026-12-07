use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/sign-out", handle)
        .name("web.sign_out_form")
        .summary("HTMX sign-out action redirecting back to /")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
) -> SlabResult<Response> {
    let removal = ctx.auth.destroy_session(&jar).await?;
    Ok(htmx::flash_redirect_for(
        &ctx.auth,
        &headers,
        jar.add(removal),
        crate::routes::rooms::show_home(),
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
    async fn sign_out_form_revokes_session_redirects_and_blocks_cross_site_csrf() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "SignOut Web",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();

        // Cross-site POST with cookie is rejected by CSRF middleware
        let csrf_req = Request::builder()
            .method(Method::POST)
            .uri("/web/sign-out")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("sec-fetch-site", "cross-site")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.request(csrf_req).await.status, StatusCode::FORBIDDEN);

        // A cookie write with neither Sec-Fetch-Site nor Origin fails closed.
        let headerless_req = Request::builder()
            .method(Method::POST)
            .uri("/web/sign-out")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.request_raw(headerless_req).await.status,
            StatusCode::FORBIDDEN
        );

        // Same-origin HTMX sign-out revokes the session and answers 200 with HX-Redirect: /
        let ok_req = Request::builder()
            .method(Method::POST)
            .uri("/web/sign-out")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("hx-request", "true")
            .header("sec-fetch-site", "same-origin")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();
        let res = app.request(ok_req).await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(
            res.headers.get("hx-redirect").and_then(|v| v.to_str().ok()),
            Some("/")
        );
        assert!(res.headers.get(header::LOCATION).is_none());

        let after = app.get_with_cookie("/api/auth/me", &cookie).await;
        assert_eq!(after.status, StatusCode::UNAUTHORIZED);

        // A plain form sign-out gets a 303 to the home page
        let second_cookie = app
            .post_json(
                "/api/auth/sign-in",
                &json!({ "email": "alice@example.com", "password": "password123" }),
            )
            .await
            .session_cookie()
            .unwrap();
        let plain = app
            .post_plain_form_with_cookie("/web/sign-out", &second_cookie, "")
            .await;
        assert_eq!(plain.status, StatusCode::SEE_OTHER);
        assert_eq!(
            plain
                .headers
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("/")
        );
        let after_plain = app.get_with_cookie("/api/auth/me", &second_cookie).await;
        assert_eq!(after_plain.status, StatusCode::UNAUTHORIZED);
    }
}
