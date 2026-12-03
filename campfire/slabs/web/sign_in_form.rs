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
        .public()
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
            .fetch_optional(ctx.db.reader())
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

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::json;

    fn sign_in_post(cookie: Option<&str>, body: &str) -> Request<Body> {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri("/web/sign-in")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("hx-request", "true")
            .header("sec-fetch-site", "same-origin");
        if let Some(c) = cookie {
            builder = builder.header(header::COOKIE, c);
        }
        builder.body(Body::from(body.to_string())).unwrap()
    }

    #[tokio::test]
    async fn sign_in_form_rejects_bad_password_and_rotates_session_on_success() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "SignIn Web",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let old_cookie = setup_res.session_cookie().unwrap();

        let bad = app
            .request(sign_in_post(
                None,
                "email=alice%40example.com&password=wrongpassword",
            ))
            .await;
        assert_eq!(bad.status, StatusCode::OK);
        assert!(bad.text().contains("Invalid email or password."));
        assert!(bad.session_cookie().is_none());

        let ok = app
            .request(sign_in_post(
                Some(&old_cookie),
                "email=alice%40example.com&password=password123",
            ))
            .await;
        assert_eq!(ok.status, StatusCode::OK);
        assert_eq!(
            ok.headers.get("hx-redirect").and_then(|v| v.to_str().ok()),
            Some("/")
        );
        let new_cookie = ok.session_cookie().expect("expected rotated cookie");
        assert_ne!(old_cookie, new_cookie);

        assert_eq!(
            app.get_with_cookie("/api/auth/me", &old_cookie)
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            app.get_with_cookie("/api/auth/me", &new_cookie)
                .await
                .status,
            StatusCode::OK
        );
    }
}
