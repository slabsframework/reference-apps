use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    icon_minus, icon_plus, load_brand_for_org, render_subscriber_row, Brand, SubscriberRow,
};

use super::_helpers::{
    load_current_organization, load_subscriber_rows, post_action_token,
    render_delete_organization_dialog, role_label, webhook_scope_for_org, CurrentOrganization,
    MAX_MONITORS, MAX_PEOPLE,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/organization", handle)
        .name("organizations.show")
        .summary(
            "Show the current organization, branding, webhooks, people, subscribers, and deletion",
        )
}

#[derive(Debug, sqlx::FromRow)]
struct MemberRow {
    id: String,
    name: String,
    email: String,
    role: String,
    /// Action tokens for this person's forms, set after the query.
    #[sqlx(skip)]
    role_token: String,
    #[sqlx(skip)]
    remove_token: String,
}

#[derive(Debug, sqlx::FromRow)]
struct PendingInvite {
    email: String,
    role: String,
}

struct OrganizationView<'a> {
    org: &'a CurrentOrganization,
    brand: &'a Brand,
    current_user_id: &'a str,
    webhooks: &'a [slabs::webhooks::WebhookRecord],
    members: &'a [MemberRow],
    pending: &'a [PendingInvite],
    subscribers: &'a [SubscriberRow],
    confirmed_subscribers: i64,
    pending_subscribers: i64,
    monitor_count: i64,
    can_administer: bool,
    remaining_slots: usize,
    delete_token: &'a str,
    now: chrono::DateTime<chrono::Utc>,
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    let can_administer = org.can_administer();

    let webhooks = ctx
        .webhooks
        .list_for_scope(webhook_scope_for_org(&org.id))
        .await?;

    let mut members: Vec<MemberRow> = sqlx::query_as(
        "SELECT u.id, u.name, u.email, m.role \
         FROM organization_members m \
         JOIN users u ON u.id = m.user_id \
         WHERE m.organization_id = ? \
         ORDER BY m.created_at ASC, u.email ASC",
    )
    .bind(&org.id)
    .fetch_all(ctx.db.reader())
    .await?;
    // Each person's forms carry their own tokens.
    let token_for = |path: &str| post_action_token(&ctx, &session.id, path);
    for member in &mut members {
        member.role_token = token_for(&crate::routes::organizations::update_member_role(
            &member.id,
        ));
        member.remove_token = token_for(&crate::routes::organizations::remove_member(&member.id));
    }

    let (monitor_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE organization_id = ?")
            .bind(&org.id)
            .fetch_one(ctx.db.reader())
            .await?;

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

    let (confirmed_subscribers,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM subscribers WHERE organization_id = ? AND confirmed = 1",
    )
    .bind(&org.id)
    .fetch_one(ctx.db.reader())
    .await?;

    let (pending_subscribers,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM subscribers WHERE organization_id = ? AND confirmed = 0",
    )
    .bind(&org.id)
    .fetch_one(ctx.db.reader())
    .await?;

    let subscribers = load_subscriber_rows(&ctx, &org.id, &session.id, can_administer).await?;

    let now = ctx.clock.now();
    let theme = crate::discovered_slabs::_layout::resolve_theme(&ctx, &jar);
    let brand = load_brand_for_org(&ctx, &org).await;
    let delete_token = token_for(crate::routes::organizations::delete_organization());
    let page = crate::discovered_slabs::_layout::shell_themed(
        &ctx,
        &brand,
        &crate::discovered_slabs::_layout::ShellNav::new(
            Some(&session),
            Some(&org),
            crate::routes::organizations::show_organization(),
        ),
        theme,
        "Organization",
        flash.as_ref(),
        render_body(&OrganizationView {
            org: &org,
            brand: &brand,
            current_user_id: &session.user_id,
            webhooks: &webhooks,
            members: &members,
            pending: &pending,
            subscribers: &subscribers,
            confirmed_subscribers,
            pending_subscribers,
            monitor_count,
            can_administer,
            remaining_slots,
            delete_token: &delete_token,
            now,
        }),
    );
    Ok((jar, page))
}

fn render_body(view: &OrganizationView<'_>) -> Markup {
    let org = view.org;
    let brand = view.brand;
    let current_user_id = view.current_user_id;
    let webhooks = view.webhooks;
    let members = view.members;
    let pending = view.pending;
    let subscribers = view.subscribers;
    let monitor_count = view.monitor_count;
    let can_administer = view.can_administer;
    let remaining_slots = view.remaining_slots;
    let delete_token = view.delete_token;
    let total_subscribers = view.confirmed_subscribers + view.pending_subscribers;

    maud! {
        div class="space-y-7" {
            header class="space-y-1" {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Organization" }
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

            @if can_administer {
                div class="grid gap-5 md:grid-cols-2" {
                    article class="card min-w-0" {
                        header {
                            h2 class="text-base font-semibold tracking-[-0.015em]" { "Site branding" }
                            p { "Set the title and tagline displayed for this organization." }
                        }
                        section {
                            form
                                method="post"
                                action=(crate::routes::settings::update_settings())
                                class="form grid gap-4"
                            {
                                div class="grid gap-1.5" {
                                    label for="site-name" class="label" { "Site name" }
                                    input
                                        id="site-name"
                                        name="site_name"
                                        type="text"
                                        required
                                        minlength="2"
                                        maxlength="80"
                                        value=(brand.site_name)
                                        class="input w-full";
                                }
                                div class="grid gap-1.5" {
                                    label for="site-tagline" class="label" { "Tagline" }
                                    input
                                        id="site-tagline"
                                        name="tagline"
                                        type="text"
                                        required
                                        maxlength="200"
                                        value=(brand.tagline)
                                        class="input w-full";
                                }
                                button type="submit" class="btn w-full sm:w-auto justify-self-start" {
                                    "Save branding"
                                }
                            }
                        }
                    }

                    article class="card min-w-0" {
                        header {
                            h2 class="text-base font-semibold tracking-[-0.015em]" { "Brand logo" }
                            p { "Upload a PNG, JPEG, WebP, or GIF image. Beacon Probes resizes it to a 128x128 PNG." }
                        }
                        section class="space-y-4" {
                            @if let Some(ref blob_id) = brand.logo_blob_id {
                                div class="flex flex-wrap items-center gap-3 min-w-0" {
                                    img
                                        src=(crate::routes::status::serve_logo(blob_id))
                                        alt=(brand.site_name)
                                        width="48"
                                        height="48"
                                        class="h-12 w-12 rounded-md border border-border object-cover shrink-0";
                                    span class="text-xs text-muted-foreground font-mono break-all" { "Current logo (" (blob_id) ")" }
                                }
                            }
                            form
                                method="post"
                                action=(crate::routes::settings::upload_logo())
                                enctype="multipart/form-data"
                                class="form grid gap-4"
                            {
                                div class="grid gap-1.5" {
                                    label for="brand-logo" class="label" { "Logo file" }
                                    input
                                        id="brand-logo"
                                        name="logo"
                                        type="file"
                                        required
                                        accept="image/png,image/jpeg,image/webp,image/gif"
                                        class="input w-full";
                                }
                                button type="submit" class="btn w-full sm:w-auto justify-self-start" {
                                    "Upload logo"
                                }
                            }
                        }
                    }
                }
            }

            article id="outgoing-webhooks-card" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Outgoing webhooks" }
                    p {
                        @if can_administer {
                            "Receive HMAC-SHA256 signed event payloads via "
                            code class="break-all font-mono" { "POST " (crate::routes::webhooks::register_webhook()) }
                            ". "
                        } @else {
                            "HMAC-SHA256 signed event callbacks registered for this organization. "
                        }
                        a href=(format!("{}#outgoing-webhooks", crate::routes::docs::show_docs())) class="underline underline-offset-4 hover:text-foreground" { "Read webhook docs" }
                        "."
                    }
                }
                section class="space-y-4" {
                    p id="webhooks-empty" class=(if webhooks.is_empty() { "text-sm text-muted-foreground" } else { "text-sm text-muted-foreground hidden" }) {
                        "No outgoing webhooks registered yet."
                    }
                    div id="webhooks-table-wrap" class=(if webhooks.is_empty() { "overflow-x-auto hidden" } else { "overflow-x-auto" }) {
                        table class="table w-full text-sm" {
                            thead {
                                tr {
                                    th { "Name" }
                                    th { "Endpoint URL" }
                                    th { "Events" }
                                    th { "Status" }
                                    @if can_administer { th class="text-right" { "Action" } }
                                }
                            }
                            tbody id="webhooks-tbody" {
                                @for hook in webhooks {
                                    tr id=(format!("webhook-row-{}", hook.id)) data-webhook-id=(hook.id) {
                                        td class="font-medium" { (hook.name) }
                                        td { code class="text-xs font-mono break-all" { (hook.url) } }
                                        td { code class="text-xs font-mono break-all" { (hook.subscribed_actions_json) } }
                                        td {
                                            @if hook.active { span class="status-pill pill-up" { "Active" } }
                                            @else { span class="status-pill pill-pending" { "Paused" } }
                                            span class="sr-only" { (hook.created_at) }
                                        }
                                        @if can_administer {
                                            td class="text-right" {
                                                button type="button" class="btn-destructive btn-sm" hx-delete=(crate::routes::webhooks::delete_webhook(&hook.id)) hx-confirm=(format!("Delete webhook {}?", hook.name)) { "Delete" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    @if can_administer {
                        form
                            method="post"
                            action=(crate::routes::webhooks::register_webhook())
                            data-json-form="true"
                            data-result-target="webhook-form-result"
                            data-webhook-table="webhooks-tbody"
                            class="form grid gap-4 max-w-2xl pt-4 border-t border-border"
                        {
                            div class="grid gap-1.5" {
                                label for="webhook-name" class="label" { "Webhook name" }
                                input
                                    id="webhook-name"
                                    name="name"
                                    type="text"
                                    autocomplete="off"
                                    required
                                    placeholder="PagerDuty / Slack bridge"
                                    class="input w-full";
                            }
                            div class="grid gap-1.5" {
                                label for="webhook-url" class="label" { "HTTPS callback URL" }
                                input
                                    id="webhook-url"
                                    name="url"
                                    type="url"
                                    autocomplete="off"
                                    spellcheck="false"
                                    required
                                    placeholder="https://hooks.example.com/beacon"
                                    class="input w-full";
                            }
                            div class="grid gap-1.5" {
                                label for="webhook-actions" class="label" { "Subscribed actions" }
                                input
                                    id="webhook-actions"
                                    name="subscribed_actions"
                                    type="text"
                                    spellcheck="false"
                                    value="incident.created,incident.updated,incident.resolved,incident.escalated"
                                    class="input w-full";
                            }
                            button type="submit" class="btn-outline w-full sm:w-auto justify-self-start" {
                                "Register webhook"
                            }
                            div id="webhook-form-result" role="status" aria-live="polite" class="empty:hidden" {}
                        }
                    }
                }
            }

            section class="space-y-3" aria-labelledby="organization-people" {
                div class="space-y-1" {
                    h2 id="organization-people" class="text-base font-semibold" { "People" }
                    @if !can_administer {
                        p class="text-sm text-muted-foreground" { "Only admins can invite or remove people and change roles." }
                    } @else if remaining_slots == 0 {
                        p class="text-sm text-muted-foreground" { "All 5 places are filled or reserved by pending invitations. The creator counts toward this limit." }
                    }
                }
                // The invite form sits inset at the top of the member list's panel.
                div class="bc-panel" {
                    @if can_administer && remaining_slots > 0 {
                        details class="bc-disclosure" {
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
                    }
                    ul class="bc-service-list" {
                        @for member in members {
                            li class="bc-service-row flex flex-wrap items-center justify-between gap-4" {
                                div class="space-y-1.5 min-w-0 flex-[1_1_15rem]" {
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
                                            input type="hidden" name="csrf_token" value=(member.role_token);
                                            @if member.role == "admin" {
                                                input type="hidden" name="role" value="member";
                                                button type="submit" class="btn-outline btn-sm" { "Make member" }
                                            } @else {
                                                input type="hidden" name="role" value="admin";
                                                button type="submit" class="btn-outline btn-sm" { "Make admin" }
                                            }
                                        }
                                        form method="post" action=(crate::routes::organizations::remove_member(&member.id)) {
                                            input type="hidden" name="csrf_token" value=(member.remove_token);
                                            button type="submit" class="btn-outline btn-sm" { "Remove person" }
                                        }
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

            article id="subscribers-card" class="card min-w-0" {
                header {
                    div class="flex flex-wrap items-start justify-between gap-3" {
                        div class="space-y-0.5 min-w-0" {
                            h2 class="text-base font-semibold tracking-[-0.015em]" { "Subscribers" }
                            p {
                                "Email recipients for this organization's status alerts. Confirmation links expire after 48 hours."
                                @if can_administer {
                                    " You can unsubscribe anyone who is not a member. Members turn their own alerts on or off from "
                                    a href=(crate::routes::settings::show_settings()) class="underline underline-offset-4" { "Account" }
                                    "."
                                }
                            }
                        }
                        div class="flex flex-wrap items-center gap-2" {
                            span class="status-pill pill-up" {
                                span class="font-mono" { (view.confirmed_subscribers) }
                                " confirmed"
                            }
                            span class="status-pill pill-pending" {
                                span class="font-mono" { (view.pending_subscribers) }
                                " pending"
                            }
                        }
                    }
                }
                section class="space-y-4" {
                    @if subscribers.is_empty() {
                        p class="text-sm text-muted-foreground" {
                            "No subscribers yet. Visitors can subscribe from the status dashboard."
                        }
                    } @else {
                        div class="overflow-x-auto" {
                            table class="table w-full text-sm" {
                                thead {
                                    tr {
                                        th { "Email" }
                                        th { "Status" }
                                        th { "Invitation" }
                                        @if can_administer {
                                            th class="text-right" { "Action" }
                                        }
                                    }
                                }
                                tbody id="subscribers-tbody" {
                                    @for sub in subscribers {
                                        (render_subscriber_row(sub, view.now, can_administer))
                                    }
                                }
                            }
                        }
                        @if total_subscribers > i64::try_from(subscribers.len()).unwrap_or(i64::MAX) {
                            p class="text-xs text-muted-foreground" {
                                "Showing the first " (subscribers.len()) " of " (total_subscribers) " subscribers."
                            }
                        }
                    }
                }
            }

            @if can_administer && !org.is_default() {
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
                        (render_delete_organization_dialog(org, members.len(), monitor_count, delete_token))
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;
    use std::time::Duration;

    #[test]
    fn people_controls_exclude_the_current_user_and_non_admins() {
        use super::*;
        let org = CurrentOrganization {
            id: "org_test".into(),
            name: "Test".into(),
            role: "admin".into(),
            memberships: Vec::new(),
        };
        let brand = Brand::default();
        let members = vec![
            MemberRow {
                id: "self".into(),
                name: "Me".into(),
                email: "me@example.com".into(),
                role: "admin".into(),
                role_token: "role-token".into(),
                remove_token: "remove-token".into(),
            },
            MemberRow {
                id: "member".into(),
                name: "Member".into(),
                email: "member@example.com".into(),
                role: "member".into(),
                role_token: "role-token".into(),
                remove_token: "remove-token".into(),
            },
            MemberRow {
                id: "admin".into(),
                name: "Admin".into(),
                email: "admin@example.com".into(),
                role: "admin".into(),
                role_token: "role-token".into(),
                remove_token: "remove-token".into(),
            },
        ];
        let html = render_body(&OrganizationView {
            org: &org,
            brand: &brand,
            current_user_id: "self",
            webhooks: &[],
            members: &members,
            pending: &[],
            subscribers: &[],
            confirmed_subscribers: 0,
            pending_subscribers: 0,
            monitor_count: 0,
            can_administer: true,
            remaining_slots: 2,
            delete_token: "test-token",
            now: chrono::DateTime::<chrono::Utc>::UNIX_EPOCH,
        })
        .into_string();
        assert!(html.contains(">Organization</h1>"));
        assert!(html.contains("Site branding"));
        assert!(html.contains("Brand logo"));
        assert!(html.contains("Outgoing webhooks"));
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
        assert!(html.contains("id=\"subscribers-card\""));
        assert!(html.contains("id=\"delete-organization-card\""));
        assert!(html.contains("id=\"delete-organization-trigger\""));
        assert!(html.contains("data-dialog-open=\"delete-organization-dialog\""));
        assert!(html.contains("id=\"delete-organization-dialog\""));
        assert!(html.contains("action=\"/organization/delete\""));
        assert!(html.contains("Delete organization permanently"));

        let branding_pos = html.find("Site branding").expect("branding card");
        let webhooks_pos = html
            .find("id=\"outgoing-webhooks-card\"")
            .expect("webhooks card");
        let people_pos = html
            .find("id=\"organization-people\"")
            .expect("people heading");
        let subscribers_pos = html
            .find("id=\"subscribers-card\"")
            .expect("subscribers card");
        let delete_pos = html
            .find("id=\"delete-organization-card\"")
            .expect("delete organization card");
        assert!(
            branding_pos < webhooks_pos
                && webhooks_pos < people_pos
                && people_pos < subscribers_pos
                && subscribers_pos < delete_pos,
            "organization page must order branding, webhooks, people, subscribers, then delete"
        );

        let full_html = render_body(&OrganizationView {
            org: &org,
            brand: &brand,
            current_user_id: "self",
            webhooks: &[],
            members: &members,
            pending: &[],
            subscribers: &[],
            confirmed_subscribers: 0,
            pending_subscribers: 0,
            monitor_count: 0,
            can_administer: true,
            remaining_slots: 0,
            delete_token: "test-token",
            now: chrono::DateTime::<chrono::Utc>::UNIX_EPOCH,
        })
        .into_string();
        assert!(!full_html.contains("data-invite-rows"));
        assert!(full_html.contains("All 5 places are filled"));
        assert!(full_html.contains("id=\"delete-organization-card\""));

        let member_html = render_body(&OrganizationView {
            org: &org,
            brand: &brand,
            current_user_id: "member",
            webhooks: &[],
            members: &members,
            pending: &[],
            subscribers: &[],
            confirmed_subscribers: 0,
            pending_subscribers: 0,
            monitor_count: 0,
            can_administer: false,
            remaining_slots: 2,
            delete_token: "test-token",
            now: chrono::DateTime::<chrono::Utc>::UNIX_EPOCH,
        })
        .into_string();
        assert!(!member_html.contains("/organization/members/"));
        assert!(!member_html.contains("invite-role-1"));
        assert!(!member_html.contains("Site branding"));
        assert!(!member_html.contains("Brand logo"));
        assert!(member_html.contains("Outgoing webhooks"));
        assert!(!member_html.contains("Register webhook"));
        assert!(!member_html.contains("id=\"webhook-name\""));
        assert!(member_html.contains("id=\"subscribers-card\""));
        assert!(!member_html.contains("id=\"delete-organization-card\""));
        assert!(!member_html.contains("id=\"delete-organization-dialog\""));
        assert!(!member_html.contains("/organization/delete"));

        let default_org = CurrentOrganization {
            id: super::super::_helpers::DEFAULT_ORGANIZATION_ID.into(),
            name: "Beacon Probes".into(),
            role: "admin".into(),
            memberships: Vec::new(),
        };
        let default_admin_html = render_body(&OrganizationView {
            org: &default_org,
            brand: &brand,
            current_user_id: "self",
            webhooks: &[],
            members: &members,
            pending: &[],
            subscribers: &[],
            confirmed_subscribers: 0,
            pending_subscribers: 0,
            monitor_count: 0,
            can_administer: true,
            remaining_slots: 2,
            delete_token: "test-token",
            now: chrono::DateTime::<chrono::Utc>::UNIX_EPOCH,
        })
        .into_string();
        assert!(!default_admin_html.contains("id=\"delete-organization-card\""));
        assert!(!default_admin_html.contains("id=\"delete-organization-dialog\""));
        assert!(!default_admin_html.contains("/organization/delete"));
    }

    #[tokio::test]
    async fn signed_in_user_sees_organization_settings_scoped_by_role_and_org() {
        let app = crate::test_app().await;
        app.get("/organization").await.assert_unauthorized();

        app.ctx
            .webhooks
            .register(
                "global",
                "Beacon Ops Slack",
                "https://hooks.example.com/beacon-ops",
                &["incident.created".to_string()],
            )
            .await
            .unwrap();

        let member_cookie = app.acting_as("usr_member", "member").await;
        let member_page = app.get_with_cookie("/organization", &member_cookie).await;
        member_page
            .assert_ok()
            .assert_contains("<title>Organization · Beacon Probes</title>")
            .assert_contains(">Organization</h1>")
            .assert_contains("Beacon Probes")
            .assert_contains("Outgoing webhooks")
            .assert_contains("Beacon Ops Slack")
            .assert_contains("https://hooks.example.com/beacon-ops")
            .assert_contains("id=\"subscribers-card\"")
            .assert_contains("Only admins can invite or remove people and change roles.");
        let member_html = member_page.text();
        assert!(!member_html.contains("Invite by email"));
        assert!(!member_html.contains("Site branding"));
        assert!(!member_html.contains("/settings/logo"));
        assert!(!member_html.contains("/api/webhooks"));
        assert!(!member_html.contains("Register webhook"));
        assert!(!member_html.contains("id=\"webhook-name\""));
        assert!(!member_html.contains("id=\"delete-organization-card\""));
        assert!(!member_html.contains("/organization/delete"));

        let signup = app
            .post_form(
                "/signup",
                "name=Alice+Admin&email=alice@example.com&password=strong-password-1",
            )
            .await;
        signup.assert_redirect("/dashboard");
        let admin_cookie = signup.session_cookie().expect("session cookie");

        let (alice_org_id,): (String,) = sqlx::query_as(
            "SELECT m.organization_id
             FROM organization_members m
             JOIN users u ON u.id = m.user_id
             WHERE u.email = 'alice@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();

        app.ctx
            .webhooks
            .register(
                &alice_org_id,
                "Alice PagerDuty",
                "https://hooks.example.com/alice-pd",
                &["incident.escalated".to_string()],
            )
            .await
            .unwrap();

        app.post_plain_form_with_cookie(
            "/settings",
            &admin_cookie,
            "site_name=Northstar+Status&tagline=Northstar+org+tagline",
        )
        .await
        .assert_redirect("/organization");

        let admin_page = app.get_with_cookie("/organization", &admin_cookie).await;
        admin_page
            .assert_ok()
            .assert_contains("<title>Organization · Northstar Status</title>")
            .assert_contains(">Organization</h1>")
            .assert_contains("Site branding")
            .assert_contains("Northstar Status")
            .assert_contains("Northstar org tagline")
            .assert_contains("/settings/logo")
            .assert_contains("enctype=\"multipart/form-data\"")
            .assert_contains("/api/webhooks")
            .assert_contains("Alice PagerDuty")
            .assert_contains("https://hooks.example.com/alice-pd")
            .assert_contains("Alice Admin")
            .assert_contains("Invite by email")
            .assert_contains("invite-email-1")
            .assert_contains("invite-email-4")
            .assert_contains("Send invitations")
            .assert_contains("Admin")
            .assert_contains("data-account-menu=\"\"")
            .assert_contains("<a href=\"/account\" class=\"bc-account-menu-item\">Account</a>")
            .assert_contains("Log out")
            .assert_contains("id=\"delete-organization-card\"")
            .assert_contains("id=\"delete-organization-dialog\"")
            .assert_contains("action=\"/organization/delete\"");
        let admin_html = admin_page.text();
        assert!(!admin_html.contains("Beacon Ops Slack"));
        assert!(!admin_html.contains("invite-email-5"));
        assert!(!admin_html.contains(">Sign out<"));
        // A single-organization user has nothing to switch to, so the menu hides the list.
        assert!(!admin_html.contains("Switch organization"));
        assert!(!admin_html.contains("action=\"/organizations/switch\""));

        // Default org admin still sees Beacon Probes branding and its own webhook, not Alice's.
        let beacon_admin_cookie = app.acting_as("usr_admin", "admin").await;
        let beacon_admin_page = app
            .get_with_cookie("/organization", &beacon_admin_cookie)
            .await;
        beacon_admin_page
            .assert_ok()
            .assert_contains("<title>Organization · Beacon Probes</title>")
            .assert_contains("Beacon Ops Slack");
        let beacon_html = beacon_admin_page.text();
        assert!(!beacon_html.contains("Northstar Status"));
        assert!(!beacon_html.contains("Alice PagerDuty"));
        assert!(!beacon_html.contains("id=\"delete-organization-card\""));
        assert!(!beacon_html.contains("id=\"delete-organization-dialog\""));
        assert!(!beacon_html.contains("/organization/delete"));
    }

    #[tokio::test]
    async fn renders_org_scoped_subscribers_card_with_status_expiry_and_resend_action() {
        let app = crate::test_app().await;
        let t0 = app.ctx.clock.now_rfc3339();
        let expired_id = id::new("sub");
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, invitation_sent_at)
             VALUES (?, 'org_beacon', ?, 0, ?, ?)",
        )
        .bind(&expired_id)
        .bind("expired@example.com")
        .bind(&t0)
        .bind(&t0)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.advance_time(Duration::from_secs(49 * 3600));
        let t1 = app.ctx.clock.now_rfc3339();

        let active_pending_id = id::new("sub");
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, invitation_sent_at)
             VALUES (?, 'org_beacon', ?, 0, ?, ?)",
        )
        .bind(&active_pending_id)
        .bind("pending@example.com")
        .bind(&t1)
        .bind(&t1)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let confirmed_id = id::new("sub");
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, confirmed_at, invitation_sent_at)
             VALUES (?, 'org_beacon', ?, 1, ?, ?, ?)",
        )
        .bind(&confirmed_id)
        .bind("confirmed@example.com")
        .bind(&t1)
        .bind(&t1)
        .bind(&t1)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let other_org = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'Other Org', 'other-org', ?)",
        )
        .bind(&other_org)
        .bind(&t1)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, confirmed_at)
             VALUES (?, ?, 'outsider@example.com', 1, ?, ?)",
        )
        .bind(id::new("sub"))
        .bind(&other_org)
        .bind(&t1)
        .bind(&t1)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        let res = app.get_with_cookie("/organization", &admin_cookie).await;
        res.assert_ok();

        let html = res.text();
        let card_start = html
            .find("id=\"subscribers-card\"")
            .expect("subscribers card");
        let card_html = &html[card_start..];

        assert!(card_html.contains("1</span> confirmed"));
        assert!(card_html.contains("2</span> pending"));
        assert!(!card_html.contains("outsider@example.com"));

        let expired_row_start = card_html
            .find(&format!("id=\"subscriber-row-{expired_id}\""))
            .expect("expired row");
        let expired_row_end = card_html[expired_row_start..]
            .find("</tr>")
            .expect("end of expired row");
        let expired_row = &card_html[expired_row_start..expired_row_start + expired_row_end];
        assert!(expired_row.contains("expired@example.com"));
        assert!(expired_row.contains("Invitation expired"));
        assert!(expired_row.contains(&format!("/settings/subscribers/{expired_id}/resend")));
        assert!(expired_row.contains("Resend invitation"));

        let pending_row_start = card_html
            .find(&format!("id=\"subscriber-row-{active_pending_id}\""))
            .expect("pending row");
        let pending_row_end = card_html[pending_row_start..]
            .find("</tr>")
            .expect("end of pending row");
        let pending_row = &card_html[pending_row_start..pending_row_start + pending_row_end];
        assert!(pending_row.contains("pending@example.com"));
        assert!(pending_row.contains("Pending"));
        assert!(pending_row.contains("Expires "));
        assert!(!pending_row.contains("Invitation expired"));
        assert!(pending_row.contains(&format!("/settings/subscribers/{active_pending_id}/resend")));

        let confirmed_row_start = card_html
            .find(&format!("id=\"subscriber-row-{confirmed_id}\""))
            .expect("confirmed row");
        let confirmed_row_end = card_html[confirmed_row_start..]
            .find("</tr>")
            .expect("end of confirmed row");
        let confirmed_row =
            &card_html[confirmed_row_start..confirmed_row_start + confirmed_row_end];
        assert!(confirmed_row.contains("confirmed@example.com"));
        assert!(confirmed_row.contains("Confirmed"));
        assert!(!confirmed_row.contains("Resend invitation"));

        let member_cookie = app.acting_as("usr_member", "member").await;
        let member_res = app.get_with_cookie("/organization", &member_cookie).await;
        member_res.assert_ok();
        let member_html = member_res.text();
        let member_card_start = member_html
            .find("id=\"subscribers-card\"")
            .expect("member subscribers card");
        let member_card = &member_html[member_card_start..];
        assert!(member_card.contains("expired@example.com"));
        assert!(member_card.contains("pending@example.com"));
        assert!(member_card.contains("confirmed@example.com"));
        assert!(!member_card.contains("Resend invitation"));
        assert!(!member_card.contains(">Action</th>"));
    }

    #[tokio::test]
    async fn header_account_menu_lists_all_orgs_with_current_page_as_next() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let org_two = id::new("org");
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

        // The Account link lives in the menu, after the organization list and before
        // Log out, and no longer in the primary nav.
        let html = monitors_page.text();
        let nav_start = html.find("aria-label=\"Primary\"").expect("primary nav");
        let menu_start = html.find("data-account-menu=\"\"").expect("account menu");
        let org_form = html
            .rfind("name=\"organization_id\"")
            .expect("org switch form");
        let account_link = html.find("href=\"/account\"").expect("account link");
        let logout_form = html.find("action=\"/logout\"").expect("logout form");
        assert!(menu_start > nav_start);
        assert!(account_link > menu_start);
        assert!(org_form < account_link && account_link < logout_form);
        assert_eq!(html.matches("href=\"/account\"").count(), 1);
        // The trigger reads "Account"; the brand already names the organization.
        assert!(html.contains("<span class=\"bc-account-trigger-label\">Account</span>"));

        let account_page = app.get_with_cookie("/account", &cookie).await;
        account_page.assert_ok();
        let account_html = account_page.text();
        let menu_start = account_html
            .find("data-account-menu=\"\"")
            .expect("account menu");
        let account_link = &account_html[menu_start..];
        assert!(account_link.contains(
            "href=\"/account\" class=\"bc-account-menu-item bc-account-menu-item-active\" aria-current=\"page\""
        ));
    }
}
