use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{load_brand, shell};

const SESSION_TTL_DAYS: i64 = 30;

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

fn login_form(email: &str, errors: &std::collections::BTreeMap<String, Vec<String>>) -> Markup {
    maud! {
        form
            id="login-form"
            method="post"
            action=(crate::routes::auth::login())
            hx-post=(crate::routes::auth::login())
            hx-swap="outerHTML"
            class="space-y-4"
        {
            (error_summary(errors))

            div class="space-y-1.5" {
                label for="login-email" class="label" { "Email" }
                input
                    id="login-email"
                    type="email"
                    name="email"
                    value=(email)
                    autocomplete="email"
                    required
                    placeholder="ops@example.com"
                    class="input w-full";
                (field_error(errors, "email"))
            }

            div class="space-y-1.5" {
                label for="login-password" class="label" { "Password" }
                input
                    id="login-password"
                    type="password"
                    name="password"
                    autocomplete="current-password"
                    required
                    class="input w-full";
                (field_error(errors, "password"))
            }

            button type="submit" class="btn-primary w-full" { "Sign in" }
        }
    }
}

async fn render_login_error(
    ctx: &AppCtx,
    headers: &HeaderMap,
    email: &str,
    errors: &std::collections::BTreeMap<String, Vec<String>>,
) -> Response {
    let partial = login_form(email, errors);
    let brand = load_brand(ctx).await;
    let full_page = shell(
        ctx,
        &brand,
        None,
        "Sign in",
        None,
        maud! {
            div class="mx-auto max-w-md" {
                section class="card" {
                    header {
                        h1 class="text-xl font-semibold" { "Sign in" }
                    }
                    section {
                        (login_form(email, errors))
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
        return Ok(render_login_error(&ctx, &headers, &email, v.errors()).await);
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
        return Ok(render_login_error(&ctx, &headers, &email, errs.errors()).await);
    };

    let mut tx = ctx.db.begin().await?;
    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user_id, &role, SESSION_TTL_DAYS)
        .await?;
    tx.commit().await?;

    let jar = jar.add(cookie);
    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        crate::routes::monitors::list_monitors(),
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
        ok.assert_redirect("/monitors");
        assert!(ok.session_cookie().is_some());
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
