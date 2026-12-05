use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::login_form;
use crate::discovered_slabs::_layout::{
    flash_redirect_for, load_brand, resolve_theme, shell_themed,
};
use crate::discovered_slabs::_organizations::bind_session_in_tx;

pub fn slab() -> SlabDef {
    SlabDef::post("/login", handle)
        .name("auth.login")
        .summary("Authenticate an operator with email and password")
        .public()
}

#[derive(Debug, Deserialize)]
struct LoginInput {
    #[serde(default)]
    email: String,
    #[serde(default)]
    password: String,
}

async fn render_login_error(
    ctx: &AppCtx,
    headers: &HeaderMap,
    jar: &CookieJar,
    email: &str,
    errors: &std::collections::BTreeMap<String, Vec<String>>,
) -> Response {
    let partial = login_form(email, errors, true);
    let brand = load_brand(ctx).await;
    let theme = resolve_theme(ctx, jar);
    let full_page = shell_themed(
        ctx,
        &brand,
        None,
        theme,
        "Sign in",
        None,
        maud! {
            div class="mx-auto max-w-md" {
                section class="card" {
                    header {
                        h1 class="text-xl font-semibold tracking-[-0.025em]" { "Sign in" }
                    }
                    section {
                        (login_form(email, errors, true))
                    }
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
    SlabForm(input): SlabForm<LoginInput>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_lowercase();

    let mut v = Validate::new();
    v.email("email", &email);
    v.required("password", &input.password);
    if !v.is_empty() {
        return Ok(render_login_error(&ctx, &headers, &jar, &email, v.errors()).await);
    }

    ctx.rate_limit.check_pair(
        &format!("login:ip:{ip}"),
        30,
        &format!("login:email:{email}"),
        10,
        300,
    )?;

    let user: Option<(String, String, String)> =
        sqlx::query_as("SELECT id, password_hash, role FROM users WHERE email = ?")
            .bind(&email)
            .fetch_optional(ctx.db.reader())
            .await?;

    let stored_hash = user.as_ref().map(|(_, hash, _)| hash.as_str());
    let verified = ctx
        .auth
        .verify_password_constant_time(&input.password, stored_hash)
        .await?;

    let Some((user_id, _hash, role)) = user.filter(|_| verified) else {
        let mut errs = Validate::new();
        errs.push("email", "Invalid email or password.");
        return Ok(render_login_error(&ctx, &headers, &jar, &email, errs.errors()).await);
    };

    let mut tx = ctx.db.begin().await?;
    let bound = bind_session_in_tx(&ctx, &mut tx, &jar, &user_id, &role, None).await?;
    tx.commit().await?;

    let jar = jar.add(bound.session_cookie).add(bound.org_cookie);
    Ok(flash_redirect_for(
        &ctx,
        &headers,
        jar,
        crate::routes::status::show_status(),
        &Flash::success("Signed in."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use slabs::prelude::*;

    async fn seed_user(app: &slabs::test::TestApp, email: &str, password: &str) {
        let hash = app.ctx.auth.hash_password(password).await.unwrap();
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at)
             VALUES (?, ?, 'Ops Lead', ?, 'admin', ?)",
        )
        .bind(id::new("usr"))
        .bind(email)
        .bind(hash)
        .bind(now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn progressive_enhancement_plain_and_htmx_login_flows() {
        let app = crate::test_app().await;
        seed_user(&app, "ops@example.com", "super-secret-pass").await;

        let plain_err = app.post_plain_form("/login", "email=bad&password=").await;
        plain_err
            .assert_unprocessable()
            .assert_contains("<!DOCTYPE html>")
            .assert_contains("data-field-error=\"email\"")
            .assert_contains("data-form-errors=\"true\"");

        let htmx_err = app.post_form("/login", "email=bad&password=").await;
        htmx_err
            .assert_unprocessable()
            .assert_contains("data-field-error=\"email\"")
            .assert_contains("id=\"login-form\"");
        assert!(!htmx_err.text().contains("<!DOCTYPE html>"));

        let ok = app
            .post_plain_form("/login", "email=ops@example.com&password=super-secret-pass")
            .await;
        ok.assert_redirect("/dashboard");
        assert!(ok.session_cookie().is_some());

        // HTMX login must return 200 OK with HX-Redirect and no Location header so XHR does not
        // follow a 303 redirect and swap the full destination page into #login-form.
        let htmx_ok = app
            .post_form("/login", "email=ops@example.com&password=super-secret-pass")
            .await;
        htmx_ok
            .assert_ok()
            .assert_header("hx-redirect", "/dashboard");
        assert!(htmx_ok.headers.get(axum::http::header::LOCATION).is_none());
        assert!(htmx_ok.session_cookie().is_some());
    }

    #[tokio::test]
    async fn enforces_rate_limit_on_repeated_login_attempts() {
        let app = crate::test_app().await;

        for _ in 0..10 {
            let res = app
                .post_form(
                    "/login",
                    "email=victim@example.com&password=wrong-password-123",
                )
                .await;
            res.assert_unprocessable();
        }

        let limited = app
            .post_form(
                "/login",
                "email=victim@example.com&password=wrong-password-123",
            )
            .await;
        limited.assert_status(StatusCode::TOO_MANY_REQUESTS);
        assert!(limited.headers.contains_key("retry-after"));
    }
}
