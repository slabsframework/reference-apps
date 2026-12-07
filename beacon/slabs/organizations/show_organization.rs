use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{icon_minus, icon_plus};

use super::_helpers::{
    load_current_organization, render_delete_organization_dialog, role_label, CurrentOrganization,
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

struct OrganizationView<'a> {
    org: &'a CurrentOrganization,
    current_user_id: &'a str,
    members: &'a [MemberRow],
    pending: &'a [PendingInvite],
    monitor_count: i64,
    can_administer: bool,
    remaining_slots: usize,
    csrf_token: &'a str,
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
    let remaining_slots =
        usize::try_from((MAX_PEOPLE - (members.len() as i64) - (pending.len() as i64)).max(0))
            .unwrap_or(0);

    let theme = crate::discovered_slabs::_layout::resolve_theme(&ctx, &jar);
    let brand = crate::discovered_slabs::_layout::load_brand_for_org(&ctx, &org).await;
    let csrf_token = html::csrf_token(&ctx.auth, &session.id);
    let page = crate::discovered_slabs::_layout::shell_themed(
        &ctx,
        &brand,
        &crate::discovered_slabs::_layout::ShellNav::new(
            Some(&session),
            Some(&org),
            crate::routes::organizations::show_organization(),
        ),
        theme,
        "Organization members",
        flash.as_ref(),
        render_body(&OrganizationView {
            org: &org,
            current_user_id: &session.user_id,
            members: &members,
            pending: &pending,
            monitor_count,
            can_administer,
            remaining_slots,
            csrf_token: &csrf_token,
        }),
    );
    Ok((jar, page))
}

fn render_body(view: &OrganizationView<'_>) -> Markup {
    let org = view.org;
    let current_user_id = view.current_user_id;
    let members = view.members;
    let pending = view.pending;
    let monitor_count = view.monitor_count;
    let can_administer = view.can_administer;
    let remaining_slots = view.remaining_slots;
    let csrf_token = view.csrf_token;
    maud! {
        div class="space-y-4" {
            div class="space-y-1" {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Organization members" }
                p class="text-sm text-muted-foreground" {
                    (org.name)
                    " · "
                    (role_label(&org.role))
                    " · "
                    (monitor_count)
                    " of "
                    (MAX_MONITORS)
                    " monitors."
                }
            }
            @if can_administer && remaining_slots > 0 {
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
                        form
                            method="post"
                            action=(crate::routes::organizations::invite_member())
                            data-invite-rows=""
                            class="space-y-4"
                        {
                            div class="hidden sm:grid sm:grid-cols-[1fr_9rem] gap-2.5 text-xs font-medium text-muted-foreground" {
                                span { "Email address" }
                                span { "Role" }
                            }
                            div class="space-y-2.5" data-invite-rows-list="" {
                                @for slot in 1..=remaining_slots {
                                    div
                                        class="grid grid-cols-1 sm:grid-cols-[1fr_9rem] gap-2.5 items-start"
                                        data-invite-row=(slot)
                                        hidden[slot > 1]
                                    {
                                        div class="space-y-1" {
                                            label for=(format!("invite-email-{slot}")) class="label sm:sr-only" {
                                                "Email address " (slot)
                                            }
                                            input
                                                id=(format!("invite-email-{slot}"))
                                                name=(format!("email_{slot}"))
                                                type="email"
                                                autocomplete="off"
                                                spellcheck="false"
                                                placeholder="teammate@example.com"
                                                required[slot == 1]
                                                data-invite-email=""
                                                class="input w-full";
                                        }
                                        div class="space-y-1" {
                                            label for=(format!("invite-role-{slot}")) class="label sm:sr-only" {
                                                "Role for email " (slot)
                                            }
                                            select
                                                id=(format!("invite-role-{slot}"))
                                                name=(format!("role_{slot}"))
                                                class="select w-full"
                                            {
                                                option value="member" selected { "Member" }
                                                option value="admin" { "Admin" }
                                            }
                                        }
                                    }
                                }
                            }
                            p class="text-xs text-muted-foreground" {
                                "Pick a role for each person. Another row appears as you fill each email, up to 5 people total. Admins can invite and remove people and change roles."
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
            @if can_administer {
                article id="delete-organization-card" class="card bc-danger-card min-w-0" {
                    header {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "Delete organization" }
                        p {
                            "Permanently delete "
                            strong class="text-foreground" { (org.name) }
                            ", its monitors, its check history, and its pending invitations. Member accounts stay active and every member receives an email notice. This action cannot be undone."
                        }
                    }
                    section {
                        a
                            id="delete-organization-trigger"
                            href=(crate::routes::organizations::confirm_delete_organization())
                            data-dialog-open="delete-organization-dialog"
                            class="btn-destructive w-full sm:w-auto"
                        {
                            "Delete organization"
                        }
                        (render_delete_organization_dialog(org, members.len(), monitor_count, csrf_token))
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
        let html = render_body(&OrganizationView {
            org: &org,
            current_user_id: "self",
            members: &members,
            pending: &[],
            monitor_count: 0,
            can_administer: true,
            remaining_slots: 2,
            csrf_token: "test-csrf",
        })
        .into_string();
        assert!(html.contains(">Organization members</h1>"));
        assert!(html.contains("Make admin"));
        assert!(html.contains("Make member"));
        assert_eq!(html.matches(">Remove person</button>").count(), 2);
        assert!(!html.contains("/organization/members/self"));
        assert!(html.contains("data-invite-rows"));
        assert!(html.contains("id=\"invite-email-1\" name=\"email_1\""));
        assert!(html.contains("id=\"invite-role-1\" name=\"role_1\""));
        assert!(html.contains("id=\"invite-email-2\" name=\"email_2\""));
        assert!(html.contains("id=\"invite-role-2\" name=\"role_2\""));
        assert!(!html.contains("invite-email-3"));
        assert!(html.contains("data-invite-row=\"1\""));
        assert!(html.contains("data-invite-row=\"2\" hidden"));
        assert!(html.contains("value=\"member\" selected"));
        assert!(html.contains("id=\"delete-organization-card\""));
        assert!(html.contains("id=\"delete-organization-trigger\""));
        assert!(html.contains("data-dialog-open=\"delete-organization-dialog\""));
        assert!(html.contains("id=\"delete-organization-dialog\""));
        assert!(html.contains("action=\"/organization/delete\""));
        assert!(html.contains("Delete organization permanently"));
        let people_pos = html
            .find("id=\"organization-people\"")
            .expect("people heading");
        let delete_pos = html
            .find("id=\"delete-organization-card\"")
            .expect("delete organization card");
        assert!(
            delete_pos > people_pos,
            "delete organization card must appear at the bottom of the organization page"
        );

        let full_html = render_body(&OrganizationView {
            org: &org,
            current_user_id: "self",
            members: &members,
            pending: &[],
            monitor_count: 0,
            can_administer: true,
            remaining_slots: 0,
            csrf_token: "test-csrf",
        })
        .into_string();
        assert!(!full_html.contains("data-invite-rows"));
        assert!(full_html.contains("All 5 places are filled"));
        assert!(full_html.contains("id=\"delete-organization-card\""));

        let html = render_body(&OrganizationView {
            org: &org,
            current_user_id: "member",
            members: &members,
            pending: &[],
            monitor_count: 0,
            can_administer: false,
            remaining_slots: 2,
            csrf_token: "test-csrf",
        })
        .into_string();
        assert!(!html.contains("/organization/members/"));
        assert!(!html.contains("invite-role-1"));
        assert!(!html.contains("id=\"delete-organization-card\""));
        assert!(!html.contains("id=\"delete-organization-dialog\""));
        assert!(!html.contains("/organization/delete"));
    }

    #[tokio::test]
    async fn signed_in_user_sees_the_current_organization() {
        let app = crate::test_app().await;
        app.get("/organization").await.assert_unauthorized();

        let member_cookie = app.acting_as("usr_member", "member").await;
        let member_page = app.get_with_cookie("/organization", &member_cookie).await;
        member_page
            .assert_ok()
            .assert_contains("<title>Organization members · Beacon Probes</title>")
            .assert_contains(">Organization members</h1>")
            .assert_contains("Beacon Probes")
            .assert_contains("Only admins can invite or remove people and change roles.");
        assert!(!member_page.text().contains("Invite by email"));
        assert!(!member_page
            .text()
            .contains("id=\"delete-organization-card\""));
        assert!(!member_page.text().contains("/organization/delete"));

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
            .assert_contains(">Organization members</h1>")
            .assert_contains("Alice Admin")
            .assert_contains("Invite by email")
            .assert_contains("invite-email-1")
            .assert_contains("invite-email-4")
            .assert_contains("Send invitations")
            .assert_contains("Admin")
            .assert_contains("data-account-menu=\"\"")
            .assert_contains("Switch organization")
            .assert_contains("Log out")
            .assert_contains("id=\"delete-organization-card\"")
            .assert_contains("id=\"delete-organization-dialog\"")
            .assert_contains("action=\"/organization/delete\"");
        assert!(!admin_page.text().contains("invite-email-5"));
        assert!(!admin_page.text().contains(">Sign out<"));
    }

    #[tokio::test]
    async fn header_account_menu_lists_all_orgs_with_current_page_as_next() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let org_two = slabs::prelude::id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'Northwind', 'northwind', ?)",
        )
        .bind(&org_two)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, 'usr_admin', 'member', ?)",
        )
        .bind(&org_two)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let cookie = app.acting_as("usr_admin", "admin").await;
        let monitors_page = app.get_with_cookie("/monitors", &cookie).await;
        monitors_page
            .assert_ok()
            .assert_contains("href=\"/organizations\"")
            .assert_contains("Switch organization")
            .assert_contains("Northwind")
            .assert_contains(&format!("value=\"{org_two}\""))
            .assert_contains("name=\"next\" value=\"/monitors\"")
            .assert_contains("action=\"/logout\"")
            .assert_contains("Log out");
    }
}
