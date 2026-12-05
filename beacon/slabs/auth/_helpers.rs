use slabs::prelude::*;
use std::collections::BTreeMap;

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
