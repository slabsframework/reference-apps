pub use crate::discovered_slabs::_organizations::*;

use slabs::prelude::*;
use std::collections::BTreeMap;

use crate::discovered_slabs::_layout::{
    attach_subscriber_remove_tokens, icon_alert_triangle, icon_arrow_right, icon_close,
    org_initial, render_email_verification_card, SubscriberRow,
};
use crate::discovered_slabs::_webhooks::{webhook_reactivate_button, webhook_status};

/// Loads the first 200 subscribers of an organization, pending ones first. For an
/// admin, every row whose email does not belong to a member gets an unsubscribe
/// token. Members manage their own alerts from Account.
pub async fn load_subscriber_rows(
    ctx: &AppCtx,
    organization_id: &str,
    session_id: &str,
    can_administer: bool,
) -> SlabResult<Vec<SubscriberRow>> {
    let mut subscribers: Vec<SubscriberRow> = sqlx::query_as(
        "SELECT s.id, s.email, s.confirmed, s.created_at, s.confirmed_at, s.invitation_sent_at,
                EXISTS (
                    SELECT 1 FROM organization_members m
                    JOIN users u ON u.id = m.user_id
                    WHERE m.organization_id = s.organization_id AND lower(u.email) = lower(s.email)
                ) AS is_member
         FROM subscribers s
         WHERE s.organization_id = ?
         ORDER BY s.confirmed ASC, s.created_at DESC
         LIMIT 200",
    )
    .bind(organization_id)
    .fetch_all(ctx.db.reader())
    .await?;
    if can_administer {
        attach_subscriber_remove_tokens(ctx, session_id, &mut subscribers);
    }
    Ok(subscribers)
}

pub fn create_organization_form(name: &str, errors: &BTreeMap<String, Vec<String>>) -> Markup {
    let invalid = errors
        .get("name")
        .is_some_and(|messages| !messages.is_empty());
    let described_by = if invalid {
        "organization-name-hint organization-name-errors"
    } else {
        "organization-name-hint"
    };
    maud! {
        form
            id="create-organization-form"
            method="post"
            action=(crate::routes::organizations::create_organization())
            hx-post=(crate::routes::organizations::create_organization())
            hx-target="this"
            hx-swap="outerHTML"
            class="space-y-4"
        {
            @if !errors.is_empty() {
                (error_summary(errors))
            }
            div class="space-y-1.5" {
                label for="organization-name" class="label" { "Organization name" }
                input
                    id="organization-name"
                    name="name"
                    type="text"
                    required
                    minlength="2"
                    maxlength="80"
                    value=(name)
                    placeholder="Acme Operations"
                    aria-invalid=[invalid.then_some("true")]
                    aria-describedby=(described_by)
                    class="input w-full";
                p id="organization-name-hint" class="text-xs text-muted-foreground" {
                    "You can have one active organization that you created. You become its admin."
                }
                @if invalid {
                    div id="organization-name-errors" {
                        (field_error(errors, "name"))
                    }
                }
            }
            div class="flex justify-end" {
                button type="submit" class="btn-primary w-full sm:w-auto" { "Create organization" }
            }
        }
    }
}

pub fn render_organizations_body(
    memberships: &[Membership],
    active_org_id: Option<&str>,
    can_create: bool,
    unverified_email: Option<&str>,
    draft_name: &str,
    errors: &BTreeMap<String, Vec<String>>,
) -> Markup {
    maud! {
        div class="mx-auto max-w-xl space-y-6" {
            div class="space-y-1" {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Your organizations" }
                p class="text-sm text-muted-foreground" {
                    @if memberships.is_empty() {
                        "You do not belong to an organization yet."
                    } @else {
                        "Choose an organization to open."
                    }
                }
            }

            @if !memberships.is_empty() {
                ul class="bc-panel bc-service-list" {
                    @for membership in memberships {
                        @let is_current = active_org_id == Some(membership.organization_id.as_str());
                        li class="bc-service-row flex flex-wrap items-center justify-between gap-4" {
                            div class="flex items-center gap-3 min-w-0 flex-1" {
                                span class="bc-org-mark" aria-hidden="true" {
                                    (org_initial(&membership.name))
                                }
                                div class="space-y-0.5 min-w-0 flex-1" {
                                    p class="font-semibold text-foreground break-words flex flex-wrap items-center gap-2" {
                                        span { (membership.name) }
                                        @if is_current {
                                            span class="badge-outline" { "Current" }
                                        }
                                    }
                                    p class="text-xs text-muted-foreground" {
                                        (role_label(&membership.role))
                                    }
                                }
                            }
                            form method="post" action=(crate::routes::organizations::switch_organization()) {
                                input type="hidden" name="organization_id" value=(membership.organization_id);
                                input type="hidden" name="next" value=(crate::routes::status::show_status());
                                button type="submit" class="btn-outline btn-sm" {
                                    span { "Open" }
                                    (icon_arrow_right("h-3.5 w-3.5"))
                                }
                            }
                        }
                    }
                }
            }

            @if can_create {
                @if let Some(email) = unverified_email {
                    (render_email_verification_card(
                        email,
                        "Verify your email address to create an organization.",
                        crate::routes::organizations::list_organizations(),
                    ))
                } @else {
                    section class="card space-y-4" aria-labelledby="create-org-heading" {
                        header class="space-y-1" {
                            h2 id="create-org-heading" class="text-base font-semibold tracking-[-0.015em]" {
                                "Create an organization"
                            }
                            p class="text-sm text-muted-foreground" {
                                "Start your own organization with its own monitors and members."
                            }
                        }
                        section {
                            (create_organization_form(draft_name, errors))
                        }
                    }
                }
            }
        }
    }
}

pub fn render_delete_organization_warning(
    org_name: &str,
    member_count: usize,
    monitor_count: i64,
) -> Markup {
    let monitor_label = if monitor_count == 1 {
        "1 monitor".to_string()
    } else {
        format!("{monitor_count} monitors")
    };

    maud! {
        div class="space-y-3 text-sm leading-relaxed text-muted-foreground" {
            p class="text-foreground font-medium" {
                "This action is permanent and cannot be undone. You cannot recover this organization after deletion."
            }
            div class="bc-danger-callout space-y-1.5" role="note" {
                p class="font-semibold text-foreground" {
                    "All organization data will be permanently deleted."
                }
                p {
                    "Beacon Probes permanently deletes "
                    strong class="text-foreground" { (org_name) }
                    ", its "
                    (monitor_label)
                    ", check history, incidents, subscribers, webhooks, branding, and pending invitations."
                }
            }
            p {
                "No user accounts are deleted. "
                @if member_count <= 1 {
                    "You keep your Beacon Probes account and receive an email confirming that you deleted "
                    strong class="text-foreground" { (org_name) }
                    "."
                } @else {
                    "All "
                    (member_count)
                    " members keep their Beacon Probes accounts and receive an email stating that you deleted "
                    strong class="text-foreground" { (org_name) }
                    "."
                }
            }
        }
    }
}

/// Action token for a `POST` to `path` in the session `session_id`. Render it in the hidden
/// `csrf_token` field of a form that deletes data or changes permissions; the slab checks it with
/// `html::verify_action_token`.
pub fn post_action_token(ctx: &AppCtx, session_id: &str, path: &str) -> String {
    html::action_token(&ctx.auth, session_id, &axum::http::Method::POST, path)
}

pub fn render_delete_organization_dialog(
    org: &CurrentOrganization,
    member_count: usize,
    monitor_count: i64,
    csrf_token: &str,
) -> Markup {
    maud! {
        dialog
            id="delete-organization-dialog"
            aria-labelledby="delete-organization-dialog-title"
            aria-describedby="delete-organization-dialog-desc"
            class="bc-confirm-dialog"
        {
            header class="bc-confirm-dialog-header" {
                div class="flex items-start gap-3 min-w-0" {
                    span class="bc-danger-emblem" aria-hidden="true" {
                        (icon_alert_triangle("h-4 w-4"))
                    }
                    h2
                        id="delete-organization-dialog-title"
                        class="text-base font-semibold tracking-[-0.015em] text-foreground pt-0.5"
                    {
                        "Delete " (org.name) "?"
                    }
                }
                form method="dialog" class="m-0 shrink-0" {
                    button
                        type="submit"
                        class="bc-confirm-dialog-close"
                        aria-label="Cancel organization deletion"
                    {
                        (icon_close("h-4 w-4"))
                    }
                }
            }
            div id="delete-organization-dialog-desc" class="bc-confirm-dialog-body" {
                (render_delete_organization_warning(&org.name, member_count, monitor_count))
            }
            footer class="bc-confirm-dialog-footer" {
                form method="dialog" class="m-0" {
                    button type="submit" class="btn-outline w-full sm:w-auto" autofocus {
                        "Cancel"
                    }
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

/// The outgoing webhooks table. `delete_headers` holds the `hx-headers` action token for each
/// webhook's Delete button, in the same order as `webhooks`.
pub fn render_webhooks_table(
    webhooks: &[slabs::webhooks::WebhookRecord],
    delete_headers: &[String],
    can_administer: bool,
) -> Markup {
    maud! {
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
                    @for (hook, delete_headers) in webhooks.iter().zip(delete_headers) {
                        tr id=(format!("webhook-row-{}", hook.id)) data-webhook-id=(hook.id) {
                            td class="font-medium" { (hook.name) }
                            td { code class="text-xs font-mono break-all" { (hook.url) } }
                            td { code class="text-xs font-mono break-all" { (hook.subscribed_actions_json) } }
                            td {
                                (webhook_status(hook))
                                span class="sr-only" { (hook.created_at) }
                            }
                            @if can_administer {
                                td class="text-right" {
                                    div class="inline-flex flex-wrap items-center justify-end gap-2" {
                                        @if !hook.active { (webhook_reactivate_button(hook)) }
                                        button type="button" class="btn-destructive btn-sm" hx-delete=(crate::routes::webhooks::delete_webhook(&hook.id)) hx-headers=(delete_headers) hx-confirm=(format!("Delete webhook {}?", hook.name)) { "Delete" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

pub fn render_invite_form(remaining_slots: usize) -> Markup {
    maud! {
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
