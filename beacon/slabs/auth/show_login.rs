use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use std::collections::BTreeMap;

use crate::discovered_slabs::_layout::{load_brand, resolve_theme, shell_themed};

pub fn slab() -> SlabDef {
    SlabDef::get("/login", handle)
        .name("auth.show_login")
        .summary("Render operator sign-in, account creation, and magic-link forms")
        .public()
}

pub fn login_form(email: &str, errors: &BTreeMap<String, Vec<String>>) -> Markup {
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
                    spellcheck="false"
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

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.optional_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand(&ctx).await;
    let empty_errors = BTreeMap::new();

    let page = shell_themed(
        &ctx,
        &brand,
        session.as_ref(),
        theme,
        "Sign in",
        flash.as_ref(),
        maud! {
            div class="mx-auto max-w-3xl space-y-6" {
                div class="space-y-1" {
                    h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Operator Access" }
                    p class="text-sm text-muted-foreground" {
                        "Sign in with your password, create an operator account, or request a one-time sign-in code."
                    }
                }

                div class="grid gap-5 md:grid-cols-2" {
                    section id="create-account" class="card" {
                        header {
                            h2 class="text-base font-semibold" { "Sign in" }
                            p class="text-xs text-muted-foreground" { "Use your Beacon operator credentials." }
                        }
                        section {
                            (login_form("", &empty_errors))
                        }
                    }

                    section id="create-account" class="card" {
                        header {
                            h2 class="text-base font-semibold" { "Create account" }
                            p class="text-xs text-muted-foreground" {
                                "The first operator account becomes workspace admin."
                            }
                        }
                        section {
                            form method="post" action=(crate::routes::auth::signup()) class="space-y-4" {
                                div class="space-y-1.5" {
                                    label for="signup-name" class="label" { "Full name" }
                                    input
                                        id="signup-name"
                                        type="text"
                                        name="name"
                                        autocomplete="name"
                                        required
                                        minlength="2"
                                        placeholder="Alex Rivera"
                                        class="input w-full";
                                }
                                div class="space-y-1.5" {
                                    label for="signup-email" class="label" { "Email" }
                                    input
                                        id="signup-email"
                                        type="email"
                                        name="email"
                                        autocomplete="email"
                                        required
                                        placeholder="alex@example.com"
                                        class="input w-full";
                                }
                                div class="space-y-1.5" {
                                    label for="signup-password" class="label" { "Password" }
                                    input
                                        id="signup-password"
                                        type="password"
                                        name="password"
                                        autocomplete="new-password"
                                        required
                                        minlength="8"
                                        aria-describedby="signup-password-hint"
                                        class="input w-full";
                                    p id="signup-password-hint" class="text-xs text-muted-foreground" {
                                        "Use at least 8 characters."
                                    }
                                }
                                button type="submit" class="btn-outline w-full" { "Create account" }
                            }
                        }
                    }
                }

                section class="card" {
                    header {
                        h2 class="text-base font-semibold" { "Passwordless Magic Link" }
                        p class="text-xs text-muted-foreground" {
                            "Receive a 6-character one-time verification code by email and verify it below."
                        }
                    }
                    section class="grid gap-6 md:grid-cols-2" {
                        form method="post" action=(crate::routes::auth::request_magic_link()) class="space-y-3" {
                            h3 class="text-sm font-medium" { "1. Request a sign-in code" }
                            div class="space-y-1.5" {
                                label for="magic-request-email" class="label" { "Email" }
                                input
                                    id="magic-request-email"
                                    type="email"
                                    name="email"
                                    required
                                    placeholder="ops@example.com"
                                    class="input w-full";
                            }
                            button type="submit" class="btn-outline w-full" { "Send sign-in code" }
                        }

                        form method="post" action=(crate::routes::auth::consume_magic_link()) class="space-y-3" {
                            h3 class="text-sm font-medium" { "2. Verify your code" }
                            div class="space-y-1.5" {
                                label for="magic-verify-email" class="label" { "Email" }
                                input
                                    id="magic-verify-email"
                                    type="email"
                                    name="email"
                                    required
                                    placeholder="ops@example.com"
                                    class="input w-full";
                            }
                            div class="space-y-1.5" {
                                label for="magic-verify-code" class="label" { "6-character code" }
                                input
                                    id="magic-verify-code"
                                    type="text"
                                    name="code"
                                    required
                                    maxlength="12"
                                    placeholder="ABC234"
                                    class="input w-full uppercase tracking-widest";
                            }
                            button type="submit" class="btn-primary w-full" { "Verify & sign in" }
                        }
                    }
                }
            }
        },
    );

    Ok((jar, page))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn renders_login_signup_and_magic_link_forms() {
        let app = crate::test_app().await;
        let res = app.get("/login").await;
        res.assert_ok()
            .assert_contains("action=\"/login\"")
            .assert_contains("action=\"/signup\"")
            .assert_contains("action=\"/auth/magic-link\"")
            .assert_contains("action=\"/auth/magic-link/verify\"");
    }
}
