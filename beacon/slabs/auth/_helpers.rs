use slabs::prelude::*;
use std::collections::BTreeMap;

/// Render the password sign-in form.
///
/// When `show_password` is `false` (initial `/login` load), the password group is hidden until the
/// user submits their email step (managed by `assets/behaviors/auth-flow.js`). When `show_password`
/// is `true` (e.g., after a 422 validation error), both email and password fields are shown right away.
pub fn login_form(
    email: &str,
    errors: &BTreeMap<String, Vec<String>>,
    show_password: bool,
) -> Markup {
    let initial_step = if show_password || !errors.is_empty() {
        "password"
    } else {
        "email"
    };

    maud! {
        form
            id="login-form"
            method="post"
            action=(crate::routes::auth::login())
            hx-post=(crate::routes::auth::login())
            hx-swap="outerHTML"
            data-auth-step=(initial_step)
            class="space-y-4"
        {
            (error_summary(errors))

            div
                class="bc-auth-email-summary"
                data-auth-email-summary=""
                hidden[initial_step == "email"]
            {
                span class="truncate text-sm font-medium text-foreground" data-auth-email-display="" {
                    (email)
                }
                button
                    type="button"
                    class="text-xs font-medium text-muted-foreground hover:text-foreground underline underline-offset-4 shrink-0 cursor-pointer"
                    data-auth-edit-email=""
                {
                    "Change"
                }
            }

            div class="space-y-1.5" data-auth-email-group="" hidden[initial_step != "email"] {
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
            }
            (field_error(errors, "email"))

            button
                type="button"
                class="btn-primary w-full"
                data-auth-continue=""
                hidden[initial_step != "email"]
            {
                "Continue"
            }

            div class="space-y-4" data-auth-password-group="" hidden[initial_step == "email"] {
                div class="space-y-1.5" {
                    div class="flex items-center justify-between gap-3" {
                        label for="login-password" class="label" { "Password" }
                        a
                            href=(crate::routes::password_resets::show_forgot())
                            class="text-xs font-medium text-muted-foreground hover:text-foreground underline underline-offset-4"
                        {
                            "Forgot password?"
                        }
                    }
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
}
