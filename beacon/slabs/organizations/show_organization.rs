use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{icon_minus, icon_plus};

use super::_helpers::{
    load_current_organization, organization_switcher, role_label, CurrentOrganization,
    MAX_MONITORS, MAX_PEOPLE,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/organization", handle)
        .name("organizations.show")
        .summary("Show the current organization, its people, and the organization switcher")
}

#[derive(Debug, sqlx::FromRow)]
struct MemberRow {
    id: String,
    name: String,
    email: String,
    role: String,
}

#[derive(Debug, sqlx::FromRow)]
struct PendingInvite {
    email: String,
    role: String,
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;

    let members: Vec<MemberRow> = sqlx::query_as(
        "SELECT u.id, u.name, u.email, m.role \
         FROM organization_members m \
         JOIN users u ON u.id = m.user_id \
         WHERE m.organization_id = ? \
         ORDER BY m.created_at ASC, u.email ASC",
    )
    .bind(&org.id)
    .fetch_all(ctx.db.reader())
    .await?;

    let (monitor_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE organization_id = ?")
            .bind(&org.id)
            .fetch_one(ctx.db.reader())
            .await?;

    let can_administer = org.can_administer();
    let pending: Vec<PendingInvite> = if can_administer {
        sqlx::query_as(
            "SELECT email, role FROM organization_invitations \
             WHERE organization_id = ? AND accepted_at IS NULL \
             ORDER BY created_at ASC, email ASC",
        )
        .bind(&org.id)
        .fetch_all(ctx.db.reader())
        .await?
    } else {
        Vec::new()
    };
    let at_capacity = (members.len() as i64) + (pending.len() as i64) >= MAX_PEOPLE;

    let theme = crate::discovered_slabs::_layout::resolve_theme(&ctx, &jar);
    let brand = crate::discovered_slabs::_layout::load_brand(&ctx).await;
    let page = crate::discovered_slabs::_layout::shell_themed(
        &ctx,
        &brand,
        Some(&session),
        theme,
        "Organization",
        flash.as_ref(),
        render_body(
            &org,
            &session.user_id,
            &members,
            &pending,
            monitor_count,
            can_administer,
            at_capacity,
        ),
    );
    Ok((jar, page))
}

fn render_body(
    org: &CurrentOrganization,
    current_user_id: &str,
    members: &[MemberRow],
    pending: &[PendingInvite],
    monitor_count: i64,
    can_administer: bool,
    at_capacity: bool,
) -> Markup {
    maud! {
        div class="space-y-4" {
            div class="space-y-1" {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { (org.name) }
                p class="text-sm text-muted-foreground" {
                    (role_label(&org.role))
                    " · "
                    (monitor_count)
                    " of "
                    (MAX_MONITORS)
                    " monitors."
                }
            }
            (organization_switcher(org))
            @if can_administer && !at_capacity {
                details class="card bc-disclosure" {
                    summary class="cursor-pointer flex items-center gap-3.5" {
                        span class="bc-disclosure-icon" aria-hidden="true" {
                            (icon_plus("h-4 w-4 bc-disclosure-open"))
                            (icon_minus("h-4 w-4 bc-disclosure-close"))
                        }
                        div class="space-y-0.5 min-w-0" {
                            p class="text-base font-semibold leading-snug tracking-[-0.015em] text-foreground" { "Invite people" }
                            p class="text-xs font-normal text-muted-foreground" { "Invite by email. Each organization can have 5 people, including its creator." }
                        }
                    }
                    section {
                        form method="post" action=(crate::routes::organizations::invite_member()) class="space-y-4" {
                            div class="space-y-1.5" {
                                label for="invite-email" class="label" { "Email addresses" }
                                textarea id="invite-email" name="email" rows="3" required aria-describedby="invite-email-help" class="textarea w-full" {}
                                p id="invite-email-help" class="text-xs text-muted-foreground" { "Separate email addresses with commas or new lines. Pending invitations count toward the limit." }
                            }
                            div class="space-y-1.5" {
                                label for="invite-role" class="label" { "Role for everyone invited" }
                                select id="invite-role" name="role" class="select w-full" {
                                    option value="member" selected { "Member" }
                                    option value="admin" { "Admin" }
                                }
                                p class="text-xs text-muted-foreground" { "Admins can invite and remove people and change their roles." }
                            }
                            div class="flex justify-end" {
                                button type="submit" class="btn w-full sm:w-auto" { "Send invitations" }
                            }
                        }
                    }
                }
            } @else if can_administer {
                p class="text-sm text-muted-foreground" { "All 5 places are filled or reserved by pending invitations. The creator counts toward this limit." }
            } @else {
                p class="text-sm text-muted-foreground" { "Only admins can invite or remove people and change roles." }
            }
            section class="space-y-3" aria-labelledby="organization-people" {
                h2 id="organization-people" class="text-base font-semibold" { "People" }
                ul class="bc-panel bc-service-list" {
                    @for member in members {
                        li class="bc-service-row flex flex-wrap items-center justify-between gap-4" {
                            div class="space-y-1.5 min-w-0 flex-1" {
                                p class="font-semibold text-foreground break-words" {
                                    (member.name)
                                    @if member.id == current_user_id {
                                        span class="text-muted-foreground" { " (you)" }
                                    }
                                }
                                p class="text-sm text-muted-foreground break-words" { (member.email) " · " (role_label(&member.role)) }
                            }
                            @if can_administer && member.id != current_user_id {
                                div class="flex flex-wrap items-center gap-2" {
                                    form method="post" action=(crate::routes::organizations::update_member_role(&member.id)) {
                                        @if member.role == "admin" {
                                            input type="hidden" name="role" value="member";
                                            button type="submit" class="btn-outline btn-sm" { "Make member" }
                                        } @else {
                                            input type="hidden" name="role" value="admin";
                                            button type="submit" class="btn-outline btn-sm" { "Make admin" }
                                        }
                                    }
                                    form method="post" action=(crate::routes::organizations::remove_member(&member.id)) {
                                        button type="submit" class="btn-outline btn-sm" { "Remove person" }
                                    }
                                }
                            }
                        }
                    }
                }
                @if can_administer && !pending.is_empty() {
                    div class="space-y-3" {
                        h3 class="text-base font-semibold" { "Waiting to join" }
                        ul class="bc-panel bc-service-list" {
                            @for invite in pending {
                                li class="bc-service-row text-sm text-muted-foreground break-words" { (invite.email) " · " (role_label(&invite.role)) }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn people_controls_exclude_the_current_user_and_non_admins() {
        use super::*;
        let org = CurrentOrganization {
            id: "org_test".into(),
            name: "Test".into(),
            role: "admin".into(),
            memberships: Vec::new(),
        };
        let members = vec![
            MemberRow {
                id: "self".into(),
                name: "Me".into(),
                email: "me@example.com".into(),
                role: "admin".into(),
            },
            MemberRow {
                id: "member".into(),
                name: "Member".into(),
                email: "member@example.com".into(),
                role: "member".into(),
            },
            MemberRow {
                id: "admin".into(),
                name: "Admin".into(),
                email: "admin@example.com".into(),
                role: "admin".into(),
            },
        ];
        let html = render_body(&org, "self", &members, &[], 0, true, false).into_string();
        assert!(html.contains("Make admin"));
        assert!(html.contains("Make member"));
        assert_eq!(html.matches(">Remove person</button>").count(), 2);
        assert!(!html.contains("/organization/members/self"));
        assert!(html.contains("id=\"invite-role\" name=\"role\""));
        assert!(html.contains("value=\"member\" selected"));

        let html = render_body(&org, "member", &members, &[], 0, false, false).into_string();
        assert!(!html.contains("/organization/members/"));
        assert!(!html.contains("invite-role"));
    }

    #[tokio::test]
    async fn signed_in_user_sees_the_current_organization() {
        let app = crate::test_app().await;
        app.get("/organization").await.assert_unauthorized();

        let member_cookie = app.acting_as("usr_member", "member").await;
        let member_page = app.get_with_cookie("/organization", &member_cookie).await;
        member_page
            .assert_ok()
            .assert_contains("Beacon Probes")
            .assert_contains("Only admins can invite or remove people and change roles.");
        assert!(!member_page.text().contains("Invite by email"));

        let signup = app
            .post_form(
                "/signup",
                "name=Alice+Admin&email=alice@example.com&password=strong-password-1",
            )
            .await;
        signup.assert_redirect("/dashboard");
        let admin_cookie = signup.session_cookie().expect("session cookie");
        let admin_page = app.get_with_cookie("/organization", &admin_cookie).await;
        admin_page
            .assert_ok()
            .assert_contains("Alice Admin")
            .assert_contains("Invite by email")
            .assert_contains("Send invitations")
            .assert_contains("Admin");
    }
}
