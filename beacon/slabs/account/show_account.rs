use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{load_brand, shell, ShellNav};

pub fn slab() -> SlabDef {
    SlabDef::get("/account", handle)
        .name("account.show_account")
        .summary("Show and edit the signed-in teammate's name")
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let brand = load_brand(&ctx).await;

    let me: Option<(String, String)> = sqlx::query_as("SELECT name, email FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await?;
    let (my_name, my_email) = me.unwrap_or_else(|| ("Teammate".to_string(), String::new()));

    let body = maud! {
        div class="space-y-7" {
            header class="space-y-1" {
                h1 { "Your account" }
                p class="text-muted-foreground" { "Teammates see this name in the team list under Settings." }
            }

            article class="card min-w-0" {
                section {
                    form
                        method="post"
                        action=(crate::routes::account::update_account())
                        class="space-y-4 max-w-md"
                    {
                        div class="space-y-1.5" {
                            label for="profile-name" class="label" { "Name" }
                            input id="profile-name" name="name" type="text" required minlength="2" maxlength="100" value=(my_name) class="input w-full";
                        }
                        div class="space-y-1" {
                            span class="label" { "Email" }
                            p class="text-sm font-mono text-muted-foreground" { (my_email) }
                        }
                        button type="submit" class="btn-outline w-full sm:w-auto" { "Save name" }
                    }
                }
            }
        }
    };

    let page = shell(
        &ctx,
        &brand,
        &ShellNav::new(Some(&session), crate::routes::account::show_account()),
        "Account",
        flash.as_ref(),
        body,
    );
    Ok((jar, page))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn shows_the_signed_in_teammates_name_and_email() {
        let app = crate::test_app().await;
        app.get("/account").await.assert_unauthorized();

        let cookie = app.acting_as("usr_1", "member").await;
        app.get_with_cookie("/account", &cookie)
            .await
            .assert_ok()
            .assert_contains("Your account")
            .assert_contains(r#"action="/account""#)
            .assert_contains(r#"aria-current="page""#);

        let settings = app
            .get_with_cookie("/settings", &cookie)
            .await
            .assert_ok()
            .text();
        assert!(!settings.contains("Your profile"));
    }
}
