use axum::{
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::LOGIN_EMAIL_COOKIE;
use crate::discovered_slabs::_layout::{
    load_brand, resolve_theme, shell_themed_with_seo, ShellNav,
};
use crate::discovered_slabs::_seo::build_login_seo;

pub fn slab() -> SlabDef {
    SlabDef::get("/login", handle)
        .name("auth.show_login")
        .summary("Render the passwordless 6-digit email sign-in flow")
        .public()
}

#[derive(Debug, Deserialize)]
struct LoginQuery {
    #[serde(default)]
    change: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabQuery(query): SlabQuery<LoginQuery>,
) -> SlabResult<Response> {
    if ctx.auth.optional_session(&jar).await?.is_some() {
        return Ok(Redirect::to(crate::routes::status::show_status()).into_response());
    }

    let (user_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(ctx.db.reader())
        .await?;
    if user_count == 0 {
        return Ok(Redirect::to(crate::routes::auth::show_setup()).into_response());
    }

    let jar = if query.change.as_deref() == Some("1") {
        jar.add(ctx.auth.clear_cookie(LOGIN_EMAIL_COOKIE))
    } else {
        jar
    };

    let pending_email = ctx.auth.verify_cookie(&jar, LOGIN_EMAIL_COOKIE);
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand(&ctx).await;
    let seo = build_login_seo(&ctx, &headers, &brand.site_name);

    let page = shell_themed_with_seo(
        &ctx,
        &brand,
        &ShellNav::new(None, crate::routes::auth::show_login()).section("Sign in"),
        theme,
        &seo,
        flash.as_ref(),
        maud! {
            div class="mx-auto w-full max-w-md py-6 sm:py-10" {
                section class="card" {
                    @if let Some(ref email) = pending_email {
                        header class="space-y-1" {
                            h1 class="text-xl font-semibold tracking-[-0.025em]" { "Enter your sign-in code" }
                            p {
                                "If "
                                strong class="font-medium text-foreground break-all" { (email) }
                                " is on this team, we emailed a 6-digit code. The code expires in 15 minutes."
                            }
                        }
                        section class="space-y-4" {
                            form
                                id="verify-code-form"
                                method="post"
                                action=(crate::routes::auth::verify_code())
                                class="space-y-4"
                            {
                                div class="space-y-1.5" {
                                    label for="login-code" class="label" { "6-digit code" }
                                    input
                                        id="login-code"
                                        type="text"
                                        name="code"
                                        inputmode="numeric"
                                        autocomplete="one-time-code"
                                        required
                                        autofocus
                                        maxlength="12"
                                        placeholder="123456"
                                        class="input w-full text-lg text-center tracking-[0.35em] font-mono";
                                }
                                button type="submit" class="btn-primary w-full" { "Sign in" }
                            }
                            div class="flex flex-wrap items-center justify-between gap-3 text-sm pt-1" {
                                form
                                    method="post"
                                    action=(crate::routes::auth::request_code())
                                    class="m-0"
                                {
                                    input type="hidden" name="email" value=(email);
                                    button type="submit" class="font-medium text-muted-foreground hover:text-foreground underline underline-offset-4 cursor-pointer" {
                                        "Send a new code"
                                    }
                                }
                                a
                                    href=(format!("{}?change=1", crate::routes::auth::show_login()))
                                    class="font-medium text-muted-foreground hover:text-foreground underline underline-offset-4"
                                {
                                    "Use a different email"
                                }
                            }
                        }
                    } @else {
                        header class="space-y-1" {
                            h1 class="text-xl font-semibold tracking-[-0.025em]" { "Sign in" }
                            p { "Enter your team email to get a 6-digit sign-in code." }
                        }
                        section {
                            form
                                id="request-code-form"
                                method="post"
                                action=(crate::routes::auth::request_code())
                                class="space-y-4"
                            {
                                div class="space-y-1.5" {
                                    label for="login-email" class="label" { "Email" }
                                    input
                                        id="login-email"
                                        type="email"
                                        name="email"
                                        autocomplete="email"
                                        spellcheck="false"
                                        required
                                        autofocus
                                        placeholder="you@example.com"
                                        class="input w-full";
                                }
                                button type="submit" class="btn-primary w-full" { "Email me a code" }
                            }
                        }
                    }
                }
            }
        },
    );

    Ok((jar, page).into_response())
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn redirects_empty_instance_to_setup_and_shows_email_form_otherwise() {
        let empty = crate::empty_test_app().await;
        empty.get("/login").await.assert_redirect("/setup");

        let app = crate::test_app().await;
        app.get("/login")
            .await
            .assert_ok()
            .assert_contains("Email me a code")
            .assert_contains("action=\"/auth/code\"");

        let cookie = app.acting_as("usr_1", "member").await;
        app.get_with_cookie("/login", &cookie)
            .await
            .assert_redirect("/");
    }
}
