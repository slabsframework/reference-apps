use axum::{extract::State, http::Method};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{avatar, load_brand, load_viewer, shell, ShellNav, Viewer};

pub fn slab() -> SlabDef {
    SlabDef::get("/account", handle)
        .name("account.show_account")
        .summary("Show and edit the signed-in teammate's name")
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let brand = load_brand(&ctx).await;
    let viewer = load_viewer(&ctx, Some(&session)).await;

    let me: Option<(String, String, Option<String>)> =
        sqlx::query_as("SELECT name, email, avatar_blob_id FROM users WHERE id = ?")
            .bind(&session.user_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    let (my_name, my_email, my_photo) =
        me.unwrap_or_else(|| ("Teammate".to_string(), String::new(), None));

    let logout_token = html::action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        crate::routes::auth::logout(),
    );
    let has_photo = my_photo.is_some();
    let me = Viewer::new(&session.user_id, &my_name).with_photo(my_photo);

    let body = maud! {
        div class="bc-account space-y-7" {
            header class="bc-account-header" {
                (avatar(&me, "bc-avatar-xl"))
                div class="min-w-0 space-y-2" {
                    div class="space-y-1" {
                        h1 class="truncate" { (my_name) }
                        p class="text-sm font-mono text-muted-foreground truncate" { (my_email) }
                    }
                    div class="bc-photo-actions" {
                        form
                            method="post"
                            action=(crate::routes::account::upload_avatar())
                            enctype="multipart/form-data"
                            class="bc-photo-form"
                        {
                            label for="avatar-file" class="btn-outline btn-sm" {
                                @if has_photo { "Change photo" } @else { "Add a photo" }
                            }
                            input
                                id="avatar-file"
                                name="avatar"
                                type="file"
                                required
                                accept="image/png,image/jpeg,image/webp,image/gif"
                                class="sr-only"
                                data-autosubmit-file="";
                            // Hidden once JavaScript submits the form as soon as a file is picked.
                            button type="submit" class="btn-outline btn-sm" data-autosubmit-fallback="" { "Upload" }
                        }
                        @if has_photo {
                            form method="post" action=(crate::routes::account::remove_avatar()) class="m-0" {
                                button type="submit" class="btn-ghost btn-sm text-muted-foreground" { "Remove photo" }
                            }
                        }
                    }
                    p class="text-xs text-muted-foreground" { "PNG, JPEG, WebP, or GIF, up to 5 MB." }
                }
            }

            article class="card min-w-0" {
                section {
                    form
                        method="post"
                        action=(crate::routes::account::update_account())
                        class="space-y-4 max-w-md"
                    {
                        div class="space-y-1.5" {
                            label for="profile-name" class="label" { "Your name" }
                            input id="profile-name" name="name" type="text" required minlength="2" maxlength="100" value=(my_name) autocomplete="name" class="input w-full";
                            p class="text-xs text-muted-foreground" { "Your name appears on incident updates you post and in the team list." }
                        }
                        button type="submit" class="btn-outline w-full sm:w-auto" { "Save name" }
                    }
                }
            }

            form method="post" action=(crate::routes::auth::logout()) class="bc-account-signout" {
                input type="hidden" name="csrf_token" value=(logout_token);
                button type="submit" class="btn-outline" { "Sign out" }
            }
        }
    };

    let page = shell(
        &ctx,
        &brand,
        &ShellNav::new(Some(&session), crate::routes::account::show_account())
            .viewer(viewer.as_ref()),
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
            .assert_contains(r#"action="/account""#)
            .assert_contains(r#"action="/logout""#)
            .assert_contains("bc-avatar-xl")
            .assert_contains(r#"aria-current="page""#);

        let settings = app
            .get_with_cookie("/settings", &cookie)
            .await
            .assert_ok()
            .text();
        assert!(!settings.contains("Your profile"));
    }
}
