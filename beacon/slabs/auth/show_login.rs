use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use std::collections::BTreeMap;

use super::_helpers::login_form;
use crate::discovered_slabs::_layout::{load_brand, resolve_theme, shell_themed, ShellNav};
use crate::discovered_slabs::_organizations::load_optional_organization;

pub fn slab() -> SlabDef {
    SlabDef::get("/login", handle)
        .name("auth.show_login")
        .summary("Render the single-card sign-in, sign-in code, and account creation flow")
        .public()
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.optional_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand(&ctx).await;
    let current_org = load_optional_organization(&ctx, &jar, session.as_ref()).await;
    let empty_errors = BTreeMap::new();

    let page = shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(
            session.as_ref(),
            current_org.as_ref(),
            crate::routes::status::show_status(),
        ),
        theme,
        "Sign in",
        flash.as_ref(),
        maud! {
            div
                class="mx-auto w-full max-w-md py-4 sm:py-8 space-y-5"
                data-auth-flow=""
                data-magic-link-url=(crate::routes::auth::request_magic_link())
            {
                section class="card" data-auth-card="" {
                    header class="space-y-1" data-auth-header="signin" {
                        h1 class="text-xl font-semibold tracking-[-0.025em]" { "Sign in" }
                        p data-auth-subtitle="" { "Enter your email to continue." }
                    }

                    header class="space-y-1" data-auth-header="signup" hidden {
                        h1 class="text-xl font-semibold tracking-[-0.025em]" { "Create an account" }
                        p { "Create your organization and become its admin." }
                    }

                    section class="space-y-4" data-auth-panel="signin" {
                        (login_form("", &empty_errors, false))

                        form
                            id="magic-verify-form"
                            method="post"
                            action=(crate::routes::auth::consume_magic_link())
                            class="space-y-4"
                            hidden
                        {
                            div class="bc-auth-email-summary" {
                                span class="truncate text-sm font-medium text-foreground" data-auth-code-email-display="" {}
                                button
                                    type="button"
                                    class="text-xs font-medium text-muted-foreground hover:text-foreground underline underline-offset-4 shrink-0 cursor-pointer"
                                    data-auth-edit-email=""
                                {
                                    "Change"
                                }
                            }

                            input id="magic-verify-email" type="hidden" name="email" value="";

                            div class="bc-auth-code-notice" role="status" aria-live="polite" {
                                p class="text-xs leading-relaxed text-muted-foreground" data-auth-code-status="" {
                                    "Sending a 6-character sign-in code..."
                                }
                                button
                                    type="button"
                                    class="text-xs font-medium text-foreground underline underline-offset-4 hover:opacity-80 shrink-0 cursor-pointer"
                                    data-auth-resend-code=""
                                {
                                    "Resend"
                                }
                            }

                            div class="space-y-1.5" {
                                label for="magic-verify-code" class="label" { "Sign-in code" }
                                input
                                    id="magic-verify-code"
                                    type="text"
                                    name="code"
                                    autocomplete="one-time-code"
                                    required
                                    maxlength="12"
                                    placeholder="ABC234"
                                    class="input w-full uppercase tracking-widest font-mono";
                            }

                            button type="submit" class="btn-primary w-full" { "Verify and sign in" }
                        }

                        div class="space-y-3" data-auth-alt-slot="" hidden {
                            div class="bc-auth-divider" aria-hidden="true" {
                                span { "or" }
                            }
                            button
                                type="button"
                                class="btn-outline w-full"
                                data-auth-use-code=""
                            {
                                "Get sign-in code instead"
                            }
                            button
                                type="button"
                                class="btn-outline w-full"
                                data-auth-use-password=""
                                hidden
                            {
                                "Sign in with password"
                            }
                        }
                    }

                    section class="space-y-4" data-auth-panel="signup" hidden {
                        form
                            id="signup-form"
                            method="post"
                            action=(crate::routes::auth::signup())
                            class="space-y-4"
                        {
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
                                label for="signup-organization-name" class="label" { "Organization name" }
                                input
                                    id="signup-organization-name"
                                    type="text"
                                    name="organization_name"
                                    autocomplete="organization"
                                    required
                                    minlength="2"
                                    maxlength="100"
                                    placeholder="Acme Ops"
                                    class="input w-full";
                            }
                            div class="space-y-1.5" {
                                label for="signup-email" class="label" { "Email" }
                                input
                                    id="signup-email"
                                    type="email"
                                    name="email"
                                    autocomplete="email"
                                    spellcheck="false"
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
                            button type="submit" class="btn-primary w-full" { "Create account" }
                        }
                    }
                }

                p class="text-center text-sm text-muted-foreground" data-auth-footer="signin" {
                    "No account? "
                    button
                        type="button"
                        class="font-medium text-foreground underline underline-offset-4 hover:opacity-80 transition-opacity cursor-pointer"
                        data-auth-switch="signup"
                    {
                        "Sign up"
                    }
                }

                p class="text-center text-sm text-muted-foreground" data-auth-footer="signup" hidden {
                    "Have an account? "
                    button
                        type="button"
                        class="font-medium text-foreground underline underline-offset-4 hover:opacity-80 transition-opacity cursor-pointer"
                        data-auth-switch="signin"
                    {
                        "Log in"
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
    async fn renders_single_card_auth_flow_with_signin_code_and_signup() {
        let app = crate::test_app().await;
        let res = app.get("/login").await;
        res.assert_ok()
            .assert_contains("data-auth-flow=\"\"")
            .assert_contains("action=\"/login\"")
            .assert_contains("action=\"/signup\"")
            .assert_contains("name=\"organization_name\"")
            .assert_contains("data-magic-link-url=\"/auth/magic-link\"")
            .assert_contains("action=\"/auth/magic-link/verify\"")
            .assert_contains("Get sign-in code instead")
            .assert_contains("Sign in with password")
            .assert_contains("No account?")
            .assert_contains("Have an account?");
    }
}
