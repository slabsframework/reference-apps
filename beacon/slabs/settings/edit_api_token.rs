use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    load_brand_for_viewer, resolve_theme, shell_themed, ShellNav,
};
use crate::discovered_slabs::_organizations::load_optional_organization;

use super::_helpers::{
    render_token_delete_note, render_token_name_field, render_token_permission, AccountToken,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/account/tokens/{token_id}/edit", handle)
        .name("settings.edit_api_token")
        .summary(
            "Page to rename or delete a personal access token when the edit dialog is unavailable",
        )
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(token_id): Path<String>,
) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let current_org = load_optional_organization(&ctx, &jar, Some(&session)).await;
    let brand = load_brand_for_viewer(&ctx, current_org.as_ref()).await;

    let now = ctx.clock.now_rfc3339();
    // slabs:allow-unscoped: reads one of the signed-in user's own tokens in any organization
    let token: AccountToken = sqlx::query_as(
        "SELECT t.id, t.description, t.permission, t.created_at, o.name AS organization_name \
         FROM slabs_access_tokens t \
         LEFT JOIN organization_access_tokens b ON b.token_id = t.id \
         LEFT JOIN organizations o ON o.id = b.organization_id \
         WHERE t.id = ? AND t.user_id = ? AND (t.expires_at IS NULL OR t.expires_at > ?)",
    )
    .bind(&token_id)
    .bind(&session.user_id)
    .bind(&now)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("Token not found."))?;

    let body = maud! {
        section class="mx-auto max-w-xl space-y-5" {
            article id="token-edit-card" class="card min-w-0" {
                header class="space-y-1" {
                    h1 class="text-xl font-semibold tracking-[-0.02em] text-foreground" { "Edit token" }
                    p { (render_token_permission(&token.permission)) }
                }
                section class="space-y-5" {
                    form
                        id="token-edit-page-form"
                        method="post"
                        action=(crate::routes::settings::update_api_token(&token.id))
                        class="form grid gap-4"
                    {
                        (render_token_name_field("token-edit-page-name", &token.description, false))
                    }
                    (render_token_delete_note(token.organization_label()))

                    div class="flex flex-col-reverse sm:flex-row sm:items-center gap-2.5 pt-2 border-t border-border" {
                        form
                            method="post"
                            action=(crate::routes::settings::delete_api_token(&token.id))
                            class="m-0 sm:mr-auto"
                        {
                            button type="submit" class="btn-destructive w-full sm:w-auto" { "Delete" }
                        }
                        a
                            href=(crate::routes::settings::show_settings())
                            class="btn-outline w-full sm:w-auto"
                        {
                            "Cancel"
                        }
                        button type="submit" form="token-edit-page-form" class="btn w-full sm:w-auto" {
                            "Update"
                        }
                    }
                }
            }
        }
    };

    Ok((
        jar,
        shell_themed(
            &ctx,
            &brand,
            &ShellNav::new(
                Some(&session),
                current_org.as_ref(),
                crate::routes::settings::show_settings(),
            ),
            theme,
            "Edit token",
            flash.as_ref(),
            body,
        ),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn owner_sees_rename_and_delete_forms_and_other_users_get_not_found() {
        let app = crate::test_app().await;
        let (token_id, _) =
            crate::org_token(&app, "usr_member", "org_beacon", "CI token", "write").await;
        let path = format!("/account/tokens/{token_id}/edit");

        app.get(&path).await.assert_unauthorized();

        let other_cookie = app.acting_as("usr_admin", "admin").await;
        app.get_with_cookie(&path, &other_cookie)
            .await
            .assert_not_found();

        let cookie = app.acting_as("usr_member", "member").await;
        app.get_with_cookie(&path, &cookie)
            .await
            .assert_ok()
            .assert_contains("<title>Edit token · Beacon Probes</title>")
            .assert_contains("value=\"CI token\"")
            .assert_contains(&format!("action=\"/account/tokens/{token_id}\""))
            .assert_contains(&format!("action=\"/account/tokens/{token_id}/delete\""))
            .assert_contains("This token can only access")
            .assert_contains("Beacon Probes")
            .assert_contains(">Update</button>")
            .assert_contains(">Delete</button>");

        // Viewing the page never changes the token.
        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_access_tokens WHERE id = ?")
                .bind(&token_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(count, 1);
    }
}
