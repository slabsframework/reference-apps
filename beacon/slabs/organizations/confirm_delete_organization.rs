use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    icon_alert_triangle, load_brand_for_org, resolve_theme, shell_themed, ShellNav,
};

use super::_helpers::{
    load_current_organization, post_action_token, render_delete_organization_warning,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/organization/delete", handle)
        .name("organizations.confirm_delete")
        .summary("Confirmation page for an admin to permanently delete the current organization")
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can delete an organization.",
        ));
    }
    if org.is_default() {
        return Err(SlabError::forbidden(
            "You cannot delete the default Beacon Probes organization.",
        ));
    }

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand_for_org(&ctx, &org).await;

    // slabs:allow-unscoped: current organization admin membership verified above
    let (member_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM organization_members WHERE organization_id = ?")
            .bind(&org.id)
            .fetch_one(ctx.db.reader())
            .await?;

    // slabs:allow-unscoped: current organization admin membership verified above
    let (monitor_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE organization_id = ?")
            .bind(&org.id)
            .fetch_one(ctx.db.reader())
            .await?;

    let member_count = usize::try_from(member_count.max(0)).unwrap_or(0);
    let csrf_token = post_action_token(
        &ctx,
        &session.id,
        crate::routes::organizations::delete_organization(),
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
                            "Delete " (org.name) "?"
                        }
                    }
                }
                section class="space-y-5" {
                    (render_delete_organization_warning(&org.name, member_count, monitor_count))

                    div class="flex flex-col-reverse sm:flex-row sm:items-center sm:justify-end gap-2.5 pt-2 border-t border-border" {
                        a
                            href=(crate::routes::organizations::show_organization())
                            class="btn-outline w-full sm:w-auto"
                        {
                            "Cancel"
                        }
                        form
                            method="post"
                            action=(crate::routes::organizations::delete_organization())
                            class="m-0"
                        {
                            input type="hidden" name="organization_id" value=(org.id);
                            input type="hidden" name="csrf_token" value=(csrf_token);
                            button type="submit" class="btn-destructive w-full sm:w-auto" {
                                "Delete organization permanently"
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
                Some(&org),
                crate::routes::organizations::show_organization(),
            ),
            theme,
            "Delete organization",
            flash.as_ref(),
            body,
        ),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;

    #[tokio::test]
    async fn only_non_default_organization_admins_can_view_the_delete_confirmation_page() {
        let app = crate::test_app().await;

        app.get("/organization/delete").await.assert_unauthorized();

        let member_cookie = app.acting_as("usr_member", "member").await;
        app.get_with_cookie("/organization/delete", &member_cookie)
            .await
            .assert_forbidden();

        // Even an admin of the default Beacon Probes organization cannot open deletion.
        let beacon_admin_cookie = app.acting_as("usr_admin", "admin").await;
        app.get_with_cookie("/organization/delete", &beacon_admin_cookie)
            .await
            .assert_forbidden();

        // Create a non-default organization with 3 members (1 admin, 2 members).
        let now = app.ctx.clock.now_rfc3339();
        let org_id = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'Acme Ops', 'acme-ops', ?)",
        )
        .bind(&org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let mut user_ids = Vec::new();
        for (idx, role) in ["admin", "member", "member"].iter().enumerate() {
            let user_id = id::new("usr");
            sqlx::query(
                "INSERT INTO users (id, email, name, password_hash, role, created_at) \
                 VALUES (?, ?, ?, 'hash', 'member', ?)",
            )
            .bind(&user_id)
            .bind(format!("acme{idx}@example.com"))
            .bind(format!("Acme User {idx}"))
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
                 VALUES (?, ?, ?, ?)",
            )
            .bind(&org_id)
            .bind(&user_id)
            .bind(role)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
            user_ids.push(user_id);
        }

        let team_member_cookie = app.acting_as(&user_ids[1], "member").await;
        app.get_with_cookie("/organization/delete", &team_member_cookie)
            .await
            .assert_forbidden();

        let team_admin_cookie = app.acting_as(&user_ids[0], "admin").await;
        let res = app
            .get_with_cookie("/organization/delete", &team_admin_cookie)
            .await;
        res.assert_ok()
            .assert_contains("Delete Acme Ops?")
            .assert_contains("This action is permanent and cannot be undone.")
            .assert_contains("No user accounts are deleted.")
            .assert_contains("All 3 members keep their Beacon Probes accounts")
            .assert_contains("action=\"/organization/delete\"")
            .assert_contains(&format!("name=\"organization_id\" value=\"{org_id}\""))
            .assert_contains("name=\"csrf_token\"")
            .assert_contains("Delete organization permanently");

        // GET never deletes the organization or any user
        let (orgs,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = ?")
            .bind(&org_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(orgs, 1);
    }
}
