use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;
use std::collections::BTreeMap;

use crate::discovered_slabs::_layout;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/sign-in", handle)
        .name("web.sign_in_form")
        .summary("HTMX form handler for signing into Campfire")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub password: String,
}

fn render_sign_in_error(
    ctx: &AppCtx,
    headers: &HeaderMap,
    errors: &BTreeMap<String, Vec<String>>,
) -> Response {
    let partial = maud! {
        div class="space-y-1.5 text-left" {
            (error_summary(errors))
            (field_error(errors, "email"))
            (field_error(errors, "password"))
        }
    };
    let full_page = _layout::auth(
        ctx,
        "Sign in · Campfire",
        None,
        maud! {
            section class="cf-panel cf-shadow space-y-4" {
                h1 class="cf-auth-title" { "Sign in failed" }
                (partial)
                div class="pt-2" {
                    a class="cf-btn w-full" href=(crate::routes::rooms::show_home()) { "Back to sign in" }
                }
            }
        },
    );
    htmx::form_error_response(headers, partial, full_page)
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<Input>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_lowercase();
    crate::discovered_slabs::_limits::check_sign_in(&ctx, &ip, &email)?;

    let mut v = Validate::new();
    v.email("email", &email)
        .required("password", &input.password);
    if !v.is_empty() {
        return Ok(render_sign_in_error(&ctx, &headers, v.errors()));
    }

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
        let mut errs = Validate::new();
        errs.push("email", "Invalid email or password.");
        return Ok(render_sign_in_error(&ctx, &headers, errs.errors()));
    };

    let mut tx = ctx.db.begin().await?;
    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user_id, &role, 30)
        .await?;
    tx.commit().await?;

    Ok(htmx::flash_redirect_for(
        &ctx.auth,
        &headers,
        jar.add(cookie),
        crate::routes::rooms::show_home(),
        &Flash::success("Signed in."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use serde_json::json;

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
            .post_form(
                "/web/sign-in",
                "email=alice%40example.com&password=wrongpassword",
            )
            .await;
        assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(bad.text().contains("Invalid email or password."));
        assert!(bad.text().contains("data-form-errors=\"true\""));
        assert!(bad.text().contains("data-field-error=\"email\""));
        assert!(bad.session_cookie().is_none());

        let bad_plain = app
            .post_plain_form(
                "/web/sign-in",
                "email=alice%40example.com&password=wrongpassword",
            )
            .await;
        assert_eq!(bad_plain.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(bad_plain.text().contains("<!DOCTYPE html>"));

        let ok = app
            .post_form_with_cookie(
                "/web/sign-in",
                &old_cookie,
                "email=alice%40example.com&password=password123",
            )
            .await;
        assert_eq!(ok.status, StatusCode::OK);
        assert_eq!(
            ok.headers.get("hx-redirect").and_then(|v| v.to_str().ok()),
            Some("/")
        );
        assert!(ok.headers.get(header::LOCATION).is_none());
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

        // Without HTMX the same slab answers with a 303 so the form still works
        let plain = app
            .post_plain_form(
                "/web/sign-in",
                "email=alice%40example.com&password=password123",
            )
            .await;
        assert_eq!(plain.status, StatusCode::SEE_OTHER);
        assert_eq!(
            plain
                .headers
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("/")
        );
        assert!(plain.session_cookie().is_some());
    }
}
