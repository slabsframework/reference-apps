use axum::{
    extract::{Path, State},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{load_brand, resolve_theme, shell_themed, ShellNav};

pub fn slab() -> SlabDef {
    SlabDef::get("/join/{code}", handle)
        .name("team.show_join")
        .summary("Render the shareable team join page for a valid join code")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    Path(code): Path<String>,
    jar: CookieJar,
) -> SlabResult<Response> {
    if ctx.auth.optional_session(&jar).await?.is_some() {
        return Ok(Redirect::to(crate::routes::status::show_status()).into_response());
    }

    let brand = load_brand(&ctx).await;
    let stored_code: Option<(Option<String>,)> =
        sqlx::query_as("SELECT join_code FROM settings WHERE id = 'default'")
            .fetch_optional(ctx.db.reader())
            .await?;

    let valid = stored_code
        .and_then(|(c,)| c)
        .is_some_and(|expected| expected == code.trim());

    if !valid {
        return Err(SlabError::not_found(
            "That invite link is no longer active. Ask a teammate for the current link.",
        ));
    }

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);

    let page = shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(None, &crate::routes::team::show_join(&code)).section("Join"),
        theme,
        &format!("Join {}", brand.site_name),
        flash.as_ref(),
        maud! {
            div class="mx-auto w-full max-w-md py-6 sm:py-10" {
                section class="card" {
                    header class="space-y-1" {
                        h1 class="text-xl font-semibold tracking-[-0.025em]" { "Join " (brand.site_name) }
                        p { "Enter your name and email address to join the team and manage monitors and incidents." }
                    }
                    section {
                        form
                            id="join-team-form"
                            method="post"
                            action=(crate::routes::team::accept_join(&code))
                            class="space-y-4"
                        {
                            div class="space-y-1.5" {
                                label for="join-name" class="label" { "Your name" }
                                input
                                    id="join-name"
                                    type="text"
                                    name="name"
                                    autocomplete="name"
                                    required
                                    minlength="2"
                                    maxlength="100"
                                    autofocus
                                    placeholder="Sam Patel"
                                    class="input w-full";
                            }
                            div class="space-y-1.5" {
                                label for="join-email" class="label" { "Your email" }
                                input
                                    id="join-email"
                                    type="email"
                                    name="email"
                                    autocomplete="email"
                                    spellcheck="false"
                                    required
                                    placeholder="sam@example.com"
                                    class="input w-full";
                            }
                            button type="submit" class="btn-primary w-full" { "Join team" }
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
    async fn renders_join_page_for_active_code_and_rejects_unknown_code() {
        let app = crate::test_app().await;
        sqlx::query("UPDATE settings SET join_code = 'JOINCODE1234' WHERE id = 'default'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        app.get("/join/JOINCODE1234")
            .await
            .assert_ok()
            .assert_contains("Join team");
        app.get("/join/WRONG").await.assert_not_found();
    }
}
