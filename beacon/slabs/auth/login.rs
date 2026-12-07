use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::login_form;
use crate::discovered_slabs::_layout::{
    flash_redirect_for, resolve_theme, shell_themed_with_seo, Brand, ShellNav,
};
use crate::discovered_slabs::_organizations::{apply_bound_session, bind_session_in_tx};
use crate::discovered_slabs::_seo::build_login_seo;

const MAX_LOGIN_ATTEMPTS_PER_EMAIL: u64 = 10;
const LOGIN_WINDOW_SECS: u64 = 300;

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
    let brand = Brand::app_default();
    let theme = resolve_theme(ctx, jar);
    let seo = build_login_seo(ctx, headers, &brand.site_name);
    let full_page = shell_themed_with_seo(
        ctx,
        &brand,
        &ShellNav::new(None, None, crate::routes::status::show_status()).section("Sign in"),
        theme,
        &seo,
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

    ctx.rate_limit.check_in("login_ip", &ip, 30, 300)?;
    // Every attempt on an account counts, across all IPs, and is charged before the password
    // check so concurrent guesses cannot slip past the cap. Someone locked out by another
    // person's guesses can still sign in with an email code.
    ctx.rate_limit.check_in(
        "login_email",
        &email,
        MAX_LOGIN_ATTEMPTS_PER_EMAIL,
        LOGIN_WINDOW_SECS,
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

    let destination = if bound.organization_count == 1 {
        crate::routes::status::show_status()
    } else {
        crate::routes::organizations::list_organizations()
    };
    let jar = apply_bound_session(&ctx, jar, bound);
    Ok(flash_redirect_for(
        &ctx,
        &headers,
        jar,
        destination,
        &Flash::success("Signed in."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use slabs::prelude::*;

    async fn seed_user(app: &slabs::test::TestApp, email: &str, password: &str) {
        let user_id = id::new("usr");
        let hash = app.ctx.auth.hash_password(password).await.unwrap();
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at)
             VALUES (?, ?, 'Ops Lead', ?, 'admin', ?)",
        )
        .bind(&user_id)
        .bind(email)
        .bind(hash)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at)
             VALUES ('org_beacon', ?, 'admin', ?)",
        )
        .bind(&user_id)
        .bind(&now)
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
        let app = crate::test_app_with_config(|c| {
            c.with_trust_proxy(true)
                .with_trusted_proxy_header("fly-client-ip")
        })
        .await;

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

    async fn login_from(
        app: &slabs::test::TestApp,
        ip: &str,
        email: &str,
        password: &str,
    ) -> slabs::test::TestResponse {
        let req = axum::http::Request::builder()
            .method(axum::http::Method::POST)
            .uri("/login")
            .header(
                axum::http::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .header("fly-client-ip", ip)
            .body(axum::body::Body::from(format!(
                "email={email}&password={password}"
            )))
            .unwrap();
        app.request(req).await
    }

    #[tokio::test]
    async fn attempts_from_many_ips_lock_only_that_account() {
        let app = crate::test_app_with_config(|c| {
            c.with_trust_proxy(true)
                .with_trusted_proxy_header("fly-client-ip")
        })
        .await;
        seed_user(&app, "victim@example.com", "correct-password-123").await;
        seed_user(&app, "bystander@example.com", "correct-password-456").await;

        // Ten guesses from ten different IPs exhaust the account's budget.
        for i in 0..10 {
            login_from(
                &app,
                &format!("203.0.113.{i}"),
                "victim@example.com",
                "wrong-password",
            )
            .await
            .assert_unprocessable();
        }
        // Password sign-in stays paused for that account until the window ends.
        login_from(
            &app,
            "192.0.2.7",
            "victim@example.com",
            "correct-password-123",
        )
        .await
        .assert_status(StatusCode::TOO_MANY_REQUESTS);

        // Other accounts are unaffected.
        login_from(
            &app,
            "203.0.113.9",
            "bystander@example.com",
            "correct-password-456",
        )
        .await
        .assert_redirect("/dashboard");
    }

    #[tokio::test]
    async fn multi_org_user_lands_on_chooser_while_single_org_user_goes_to_dashboard() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let hash = app
            .ctx
            .auth
            .hash_password("super-secret-pass")
            .await
            .unwrap();

        let single_id = id::new("usr");
        let multi_id = id::new("usr");
        for (uid, email) in [
            (&single_id, "one@example.com"),
            (&multi_id, "two@example.com"),
        ] {
            sqlx::query(
                "INSERT INTO users (id, email, name, password_hash, role, created_at) \
                 VALUES (?, ?, 'Operator', ?, 'member', ?)",
            )
            .bind(uid)
            .bind(email)
            .bind(&hash)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        let second_org = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'Beta Ops', 'beta-ops', ?)",
        )
        .bind(&second_org)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES ('org_beacon', ?, 'member', ?), ('org_beacon', ?, 'admin', ?), (?, ?, 'member', ?)",
        )
        .bind(&single_id)
        .bind(&now)
        .bind(&multi_id)
        .bind(&now)
        .bind(&second_org)
        .bind(&multi_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.post_plain_form("/login", "email=one@example.com&password=super-secret-pass")
            .await
            .assert_redirect("/dashboard");

        app.post_plain_form("/login", "email=two@example.com&password=super-secret-pass")
            .await
            .assert_redirect("/organizations");

        // User with zero organizations also lands on /organizations instead of a dead-end
        let zero_id = id::new("usr");
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at) \
             VALUES (?, 'zero@example.com', 'Zero', ?, 'member', ?)",
        )
        .bind(&zero_id)
        .bind(&hash)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        app.post_plain_form(
            "/login",
            "email=zero@example.com&password=super-secret-pass",
        )
        .await
        .assert_redirect("/organizations");
    }
}
