use axum::{
    extract::State,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{load_brand, resolve_theme, shell_themed, ShellNav};

pub fn slab() -> SlabDef {
    SlabDef::get("/setup", handle)
        .name("auth.show_setup")
        .summary("Render first-run setup when the instance has no team members yet")
        .public()
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Response> {
    let (user_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(ctx.db.reader())
        .await?;
    if user_count > 0 {
        return Ok(Redirect::to(crate::routes::auth::show_login()).into_response());
    }

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand(&ctx).await;

    let page = shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(None, crate::routes::auth::show_setup()).section("Setup"),
        theme,
        "Set up your status page",
        flash.as_ref(),
        maud! {
            div class="mx-auto w-full max-w-md py-6 sm:py-10" {
                section class="card" {
                    header class="space-y-1" {
                        h1 class="text-xl font-semibold tracking-[-0.025em]" { "Set up your status page" }
                        p { "Name your status page and create the first team account. You will be signed in right away." }
                    }
                    section {
                        form
                            id="setup-form"
                            method="post"
                            action=(crate::routes::auth::complete_setup())
                            class="space-y-4"
                        {
                            div class="space-y-1.5" {
                                label for="setup-site-name" class="label" { "Status page name" }
                                input
                                    id="setup-site-name"
                                    type="text"
                                    name="site_name"
                                    value=(brand.site_name)
                                    required
                                    minlength="2"
                                    maxlength="80"
                                    autofocus
                                    placeholder="Acme Status"
                                    class="input w-full";
                            }
                            div class="space-y-1.5" {
                                label for="setup-name" class="label" { "Your name" }
                                input
                                    id="setup-name"
                                    type="text"
                                    name="name"
                                    autocomplete="name"
                                    required
                                    minlength="2"
                                    maxlength="100"
                                    placeholder="Alex Rivera"
                                    class="input w-full";
                            }
                            div class="space-y-1.5" {
                                label for="setup-email" class="label" { "Your email" }
                                input
                                    id="setup-email"
                                    type="email"
                                    name="email"
                                    autocomplete="email"
                                    spellcheck="false"
                                    required
                                    placeholder="alex@example.com"
                                    class="input w-full";
                            }
                            button type="submit" class="btn-primary w-full" { "Finish setup" }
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
    async fn renders_setup_on_empty_instance_and_redirects_once_claimed() {
        let empty = crate::empty_test_app().await;
        empty
            .get("/setup")
            .await
            .assert_ok()
            .assert_contains("Set up your status page");

        let seeded = crate::test_app().await;
        seeded.get("/setup").await.assert_redirect("/login");
    }
}
