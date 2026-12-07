use axum::extract::State;
use axum::http::Method;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    icon_alert_triangle, load_brand_for_viewer, resolve_theme, shell_themed, ShellNav,
};
use crate::discovered_slabs::_organizations::load_optional_organization;

use super::_helpers::{
    load_account_organizations, render_delete_account_warning, DeleteAccountImpact,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/settings/account/delete", handle)
        .name("settings.confirm_delete_account")
        .summary("Confirmation page for permanently deleting the signed-in user account")
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let current_org = load_optional_organization(&ctx, &jar, Some(&session)).await;
    let brand = load_brand_for_viewer(&ctx, current_org.as_ref()).await;

    let orgs = load_account_organizations(ctx.db.reader(), &session.user_id).await?;
    let impact = DeleteAccountImpact::from_organizations(orgs);
    let csrf_token = html::action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        crate::routes::settings::delete_account(),
    );

    let body = maud! {
        section class="mx-auto max-w-xl space-y-5" {
            article class="card bc-danger-card min-w-0" {
                header class="space-y-2" {
                    div class="flex items-center gap-3" {
                        span class="bc-danger-emblem" aria-hidden="true" {
                            (icon_alert_triangle("h-4 w-4"))
                        }
                        h1 class="text-xl font-semibold tracking-[-0.02em] text-foreground" {
                            (impact.modal_title())
                        }
                    }
                }
                section class="space-y-5" {
                    (render_delete_account_warning(&impact))

                    div class="flex flex-col-reverse sm:flex-row sm:items-center sm:justify-end gap-2.5 pt-2 border-t border-border" {
                        a
                            href=(crate::routes::settings::show_settings())
                            class="btn-outline w-full sm:w-auto"
                        {
                            "Cancel"
                        }
                        form
                            method="post"
                            action=(crate::routes::settings::delete_account())
                            class="m-0"
                        {
                            input type="hidden" name="csrf_token" value=(csrf_token);
                            button type="submit" class="btn-destructive w-full sm:w-auto" {
                                (impact.confirm_button_label())
                            }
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
            "Delete account",
            flash.as_ref(),
            body,
        ),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn confirm_page_requires_session_and_warns_about_sole_member_organization() {
        let app = crate::test_app().await;

        app.get("/settings/account/delete")
            .await
            .assert_unauthorized();

        // Shared organization member does not see organization deletion warning
        let member_cookie = app.acting_as("usr_member", "member").await;
        let shared = app
            .get_with_cookie("/settings/account/delete", &member_cookie)
            .await;
        shared
            .assert_ok()
            .assert_contains("Delete your account?")
            .assert_contains("This action is permanent and cannot be undone.")
            .assert_contains("action=\"/settings/account/delete\"")
            .assert_contains("name=\"csrf_token\"")
            .assert_contains("Delete account permanently");
        assert!(!shared
            .text()
            .contains("Your organization will also be deleted."));

        // Sole member of a newly created organization is warned it will be deleted too
        let signup = app
            .post_form(
                "/signup",
                "name=Solo+Ops&email=solo@example.com&password=strong-password-1",
            )
            .await;
        let solo_cookie = signup.session_cookie().expect("solo session");

        let solo = app
            .get_with_cookie("/settings/account/delete", &solo_cookie)
            .await;
        solo.assert_ok()
            .assert_contains("Delete your account and organization?")
            .assert_contains("Your organization will also be deleted.")
            .assert_contains("Solo's Organization")
            .assert_contains("Delete account and organization");

        // GET never mutates the user or organization
        let (users,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM users WHERE email = 'solo@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(users, 1);

        // Sole member of the default Beacon Probes organization is told it stays active.
        sqlx::query(
            "DELETE FROM organization_members WHERE organization_id = 'org_beacon' AND user_id != 'usr_admin'",
        )
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        let beacon_admin_cookie = app.acting_as("usr_admin", "admin").await;
        let sole_default = app
            .get_with_cookie("/settings/account/delete", &beacon_admin_cookie)
            .await;
        sole_default
            .assert_ok()
            .assert_contains("Delete your account?")
            .assert_contains("Delete account permanently")
            .assert_contains(
                "Your membership in Beacon Probes ends. The default Beacon Probes organization stays active.",
            );
        assert!(!sole_default
            .text()
            .contains("Your organization will also be deleted."));
    }
}
