use std::collections::BTreeMap;

use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    format_timestamp, icon_alert_triangle, icon_close, load_brand_for_viewer, resolve_theme,
    shell_themed, ShellNav,
};
use crate::discovered_slabs::_organizations::{
    is_default_organization, load_optional_organization,
};
use crate::discovered_slabs::_passwords::{
    first_invalid_input, render_password_input, render_revoke_tokens_checkbox, PasswordInput,
    PASSWORD_LENGTH_HINT,
};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccountOrganizationStatus {
    pub organization_id: String,
    pub name: String,
    pub member_count: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct OrganizationSubscriptionRow {
    pub organization_id: String,
    pub organization_name: String,
    pub is_member: i64,
    pub is_subscribed: i64,
    pub confirmed: i64,
}

pub async fn load_account_incident_subscriptions<'e, E>(
    executor: E,
    user_id: &str,
    email: &str,
) -> SlabResult<Vec<OrganizationSubscriptionRow>>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    // slabs:allow-scan: rel is a small materialized UNION of two indexed per-user lookups
    let rows = sqlx::query_as(
        "SELECT o.id AS organization_id,
                o.name AS organization_name,
                CASE WHEN m.user_id IS NOT NULL THEN 1 ELSE 0 END AS is_member,
                CASE WHEN s.id IS NOT NULL THEN 1 ELSE 0 END AS is_subscribed,
                COALESCE(s.confirmed, 0) AS confirmed
         FROM (
             SELECT organization_id FROM organization_members WHERE user_id = ?
             UNION
             SELECT organization_id FROM subscribers WHERE email = ?
         ) rel
         JOIN organizations o ON o.id = rel.organization_id
         LEFT JOIN organization_members m
             ON m.organization_id = o.id AND m.user_id = ?
         LEFT JOIN subscribers s
             ON s.organization_id = o.id AND s.email = ?
         ORDER BY o.name COLLATE NOCASE ASC, o.id ASC",
    )
    .bind(user_id)
    .bind(email)
    .bind(user_id)
    .bind(email)
    .fetch_all(executor)
    .await?;
    Ok(rows)
}

pub fn render_incident_subscriptions_content(
    subscriptions: &[OrganizationSubscriptionRow],
) -> Markup {
    maud! {
        div id="incident-subscriptions-content" class="space-y-4" {
            @if subscriptions.is_empty() {
                p class="text-sm text-muted-foreground" {
                    "You are not subscribed to incident notifications for any organization."
                }
            } @else {
                div class="overflow-x-auto" {
                    table class="table w-full text-sm" {
                        thead {
                            tr {
                                th { "Organization" }
                                th { "Notifications" }
                                th class="text-right" { "Action" }
                            }
                        }
                        tbody id="incident-subscriptions-tbody" {
                            @for sub in subscriptions {
                                tr id=(format!("subscription-row-{}", sub.organization_id)) {
                                    td class="align-middle" {
                                        div class="space-y-0.5 min-w-0" {
                                            p class="font-medium text-foreground break-words" {
                                                (sub.organization_name)
                                            }
                                            p class="text-xs text-muted-foreground" {
                                                @if sub.is_member != 0 {
                                                    "Member"
                                                } @else {
                                                    "External subscription"
                                                }
                                            }
                                        }
                                    }
                                    td class="align-middle" {
                                        @if sub.is_subscribed != 0 && sub.confirmed != 0 {
                                            span class="status-pill pill-up" { "Subscribed" }
                                        } @else if sub.is_subscribed != 0 {
                                            span class="status-pill pill-pending" { "Pending confirmation" }
                                        } @else {
                                            span class="status-pill pill-pending" { "Unsubscribed" }
                                        }
                                    }
                                    td class="text-right align-middle" {
                                        @if sub.is_subscribed != 0 {
                                            form
                                                method="post"
                                                action=(crate::routes::settings::unsubscribe_organization(&sub.organization_id))
                                                hx-post=(crate::routes::settings::unsubscribe_organization(&sub.organization_id))
                                                hx-target="#incident-subscriptions-content"
                                                hx-swap="outerHTML"
                                                class="inline-block m-0"
                                            {
                                                button type="submit" class="btn-outline btn-sm" {
                                                    "Unsubscribe"
                                                }
                                            }
                                        } @else {
                                            form
                                                method="post"
                                                action=(crate::routes::settings::subscribe_organization(&sub.organization_id))
                                                hx-post=(crate::routes::settings::subscribe_organization(&sub.organization_id))
                                                hx-target="#incident-subscriptions-content"
                                                hx-swap="outerHTML"
                                                class="inline-block m-0"
                                            {
                                                button type="submit" class="btn-outline btn-sm" {
                                                    "Subscribe"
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
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeleteAccountImpact {
    pub sole_member_orgs: Vec<AccountOrganizationStatus>,
    pub shared_org_count: usize,
    pub preserves_default_org: bool,
}

impl DeleteAccountImpact {
    pub fn from_organizations(orgs: Vec<AccountOrganizationStatus>) -> Self {
        let mut sole_member_orgs = Vec::new();
        let mut shared_org_count = 0;
        let mut preserves_default_org = false;
        for org in orgs {
            if org.member_count <= 1 {
                if is_default_organization(&org.organization_id) {
                    preserves_default_org = true;
                } else {
                    sole_member_orgs.push(org);
                }
            } else {
                shared_org_count += 1;
            }
        }
        Self {
            sole_member_orgs,
            shared_org_count,
            preserves_default_org,
        }
    }

    pub fn modal_title(&self) -> &'static str {
        match self.sole_member_orgs.len() {
            0 => "Delete your account?",
            1 => "Delete your account and organization?",
            _ => "Delete your account and organizations?",
        }
    }

    pub fn confirm_button_label(&self) -> &'static str {
        match self.sole_member_orgs.len() {
            0 => "Delete account permanently",
            1 => "Delete account and organization",
            _ => "Delete account and organizations",
        }
    }
}

pub async fn load_account_organizations<'e, E>(
    executor: E,
    user_id: &str,
) -> SlabResult<Vec<AccountOrganizationStatus>>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let rows = sqlx::query_as(
        "SELECT m.organization_id, o.name, \
                (SELECT COUNT(*) FROM organization_members m2 WHERE m2.organization_id = m.organization_id) AS member_count \
         FROM organization_members m \
         JOIN organizations o ON o.id = m.organization_id \
         WHERE m.user_id = ? \
         ORDER BY m.created_at ASC, m.organization_id ASC",
    )
    .bind(user_id)
    .fetch_all(executor)
    .await?;
    Ok(rows)
}

pub fn render_delete_account_warning(impact: &DeleteAccountImpact) -> Markup {
    maud! {
        div class="space-y-3 text-sm leading-relaxed text-muted-foreground" {
            p class="text-foreground font-medium" {
                "This action is permanent and cannot be undone. You cannot recover your account after deletion."
            }
            p {
                "Beacon Probes deletes your user account, active sessions, and personal access tokens immediately."
            }

            @match impact.sole_member_orgs.as_slice() {
                [] => {}
                [sole_org] => {
                    div class="bc-danger-callout space-y-1.5" role="note" {
                        p class="font-semibold text-foreground" {
                            "Your organization will also be deleted."
                        }
                        p {
                            "You are the only member left in "
                            strong class="text-foreground" { (sole_org.name) }
                            ". Deleting your account also permanently deletes "
                            strong class="text-foreground" { (sole_org.name) }
                            ", its monitors, check history, incidents, subscribers, webhooks, branding, and pending invitations."
                        }
                    }
                }
                sole_orgs => {
                    div class="bc-danger-callout space-y-2" role="note" {
                        p class="font-semibold text-foreground" {
                            "These organizations will also be deleted."
                        }
                        p {
                            "You are the only member left in the organizations below. Deleting your account also permanently deletes them and their monitors, check history, incidents, subscribers, webhooks, branding, and pending invitations:"
                        }
                        ul class="list-disc pl-5 space-y-1 text-foreground font-medium" {
                            @for org in sole_orgs {
                                li { (org.name) }
                            }
                        }
                    }
                }
            }

            @if impact.shared_org_count > 0 {
                p {
                    @if impact.sole_member_orgs.is_empty() {
                        "Your organization memberships are removed. Organizations with other members remain active."
                    } @else {
                        "Other organizations you belong to remain active for their remaining members."
                    }
                }
            }

            @if impact.preserves_default_org {
                p {
                    "Your membership in Beacon Probes ends. The default Beacon Probes organization stays active."
                }
            }
        }
    }
}

pub fn render_delete_account_dialog(impact: &DeleteAccountImpact, csrf_token: &str) -> Markup {
    maud! {
        dialog
            id="delete-account-dialog"
            aria-labelledby="delete-account-dialog-title"
            aria-describedby="delete-account-dialog-desc"
            class="bc-confirm-dialog"
        {
            header class="bc-confirm-dialog-header" {
                div class="flex items-start gap-3 min-w-0" {
                    span class="bc-danger-emblem" aria-hidden="true" {
                        (icon_alert_triangle("h-4 w-4"))
                    }
                    h2
                        id="delete-account-dialog-title"
                        class="text-base font-semibold tracking-[-0.015em] text-foreground pt-0.5"
                    {
                        (impact.modal_title())
                    }
                }
                form method="dialog" class="m-0 shrink-0" {
                    button
                        type="submit"
                        class="bc-confirm-dialog-close"
                        aria-label="Cancel account deletion"
                    {
                        (icon_close("h-4 w-4"))
                    }
                }
            }
            div id="delete-account-dialog-desc" class="bc-confirm-dialog-body" {
                (render_delete_account_warning(impact))
            }
            footer class="bc-confirm-dialog-footer" {
                form method="dialog" class="m-0" {
                    button type="submit" class="btn-outline w-full sm:w-auto" autofocus {
                        "Cancel"
                    }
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

/// Shared dialog that renames or deletes one personal access token. Each row's
/// Edit link fills it through `assets/behaviors/settings-forms.js`.
pub const TOKEN_EDIT_DIALOG_ID: &str = "token-edit-dialog";
const TOKEN_ID_PLACEHOLDER: &str = "__TOKEN_ID__";
const NO_ORGANIZATION_LABEL: &str = "No organization";

/// A personal access token on the Account page, listed across every organization.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccountToken {
    pub id: String,
    pub description: String,
    pub permission: String,
    pub created_at: String,
    pub organization_name: Option<String>,
}

impl AccountToken {
    pub fn organization_label(&self) -> &str {
        self.organization_name
            .as_deref()
            .unwrap_or(NO_ORGANIZATION_LABEL)
    }
}

/// Every active personal access token the user owns, whatever organization is active.
pub async fn load_account_tokens<'e, E>(
    executor: E,
    user_id: &str,
    now: &str,
) -> SlabResult<Vec<AccountToken>>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    // slabs:allow-unscoped: lists the signed-in user's own tokens across all their organizations
    let rows = sqlx::query_as(
        "SELECT t.id, t.description, t.permission, t.created_at, o.name AS organization_name \
         FROM slabs_access_tokens t \
         LEFT JOIN organizations o ON o.id = t.scope \
         WHERE t.user_id = ? AND (t.expires_at IS NULL OR t.expires_at > ?) \
         ORDER BY t.created_at DESC, t.id DESC",
    )
    .bind(user_id)
    .bind(now)
    .fetch_all(executor)
    .await?;
    Ok(rows)
}

pub fn render_token_permission(permission: &str) -> Markup {
    maud! {
        @if permission == "write" {
            span class="status-pill pill-pending" { "Read and write" }
        } @else {
            span class="status-pill pill-up" { "Read-only" }
        }
    }
}

pub fn render_token_row(token: &AccountToken) -> Markup {
    maud! {
        tr data-token-id=(token.id) {
            td class="font-medium break-words" { (token.description) }
            td class="break-words" { (token.organization_label()) }
            td { (render_token_permission(&token.permission)) }
            td class="text-xs text-muted-foreground" { (format_timestamp(&token.created_at)) }
            td class="text-right" {
                a
                    href=(crate::routes::settings::edit_api_token(&token.id))
                    data-dialog-open=(TOKEN_EDIT_DIALOG_ID)
                    data-token-edit
                    data-token-id=(token.id)
                    data-token-name=(token.description)
                    data-token-organization=(token.organization_label())
                    aria-label=(format!("Edit token {}", token.description))
                    class="btn-outline btn-sm"
                {
                    "Edit"
                }
            }
        }
    }
}

/// Edit link URL with a placeholder the browser swaps for a new token's ID.
pub fn token_edit_href_template() -> String {
    crate::routes::settings::edit_api_token(TOKEN_ID_PLACEHOLDER)
}

pub fn render_token_name_field(input_id: &str, value: &str, autofocus: bool) -> Markup {
    maud! {
        div class="grid gap-1.5" {
            label for=(input_id) class="label" { "Name" }
            input
                id=(input_id)
                name="description"
                type="text"
                autocomplete="off"
                required
                maxlength="120"
                value=(value)
                autofocus[autofocus]
                data-token-edit-name
                class="input w-full";
        }
    }
}

pub fn render_token_delete_note(organization: &str) -> Markup {
    maud! {
        p class="text-sm text-muted-foreground" {
            "This token can only access "
            strong class="text-foreground" data-token-edit-organization { (organization) }
            ". Deleting it revokes it right away, and scripts that use it stop working."
        }
    }
}

pub fn render_token_edit_dialog() -> Markup {
    let update_action = crate::routes::settings::update_api_token(TOKEN_ID_PLACEHOLDER);
    let delete_action = crate::routes::settings::delete_api_token(TOKEN_ID_PLACEHOLDER);
    maud! {
        dialog
            id=(TOKEN_EDIT_DIALOG_ID)
            aria-labelledby="token-edit-dialog-title"
            class="bc-confirm-dialog"
        {
            header class="bc-confirm-dialog-header" {
                h2
                    id="token-edit-dialog-title"
                    class="text-base font-semibold tracking-[-0.015em] text-foreground pt-0.5"
                {
                    "Edit token"
                }
                form method="dialog" class="m-0 shrink-0" {
                    button type="submit" class="bc-confirm-dialog-close" aria-label="Close" {
                        (icon_close("h-4 w-4"))
                    }
                }
            }
            div class="bc-confirm-dialog-body space-y-4" {
                form
                    id="token-edit-form"
                    method="post"
                    action=(update_action)
                    data-action-template=(update_action)
                    class="form grid gap-4"
                {
                    (render_token_name_field("token-edit-name", "", true))
                }
                (render_token_delete_note(""))
            }
            footer class="bc-confirm-dialog-footer" {
                form
                    method="post"
                    action=(delete_action)
                    data-action-template=(delete_action)
                    class="m-0 sm:mr-auto"
                {
                    button type="submit" class="btn-destructive w-full sm:w-auto" { "Delete" }
                }
                form method="dialog" class="m-0" {
                    button type="submit" class="btn-outline w-full sm:w-auto" { "Cancel" }
                }
                button type="submit" form="token-edit-form" class="btn w-full sm:w-auto" {
                    "Update"
                }
            }
        }
    }
}

pub const CHANGE_PASSWORD_DIALOG_ID: &str = "change-password-dialog";
const CHANGE_PASSWORD_FORM_ID: &str = "change-password-form";
const CHANGE_PASSWORD_SUBMIT_ID: &str = "change-password-submit";
const CHANGE_PASSWORD_NOTE: &str =
    "Enter your current password, then choose a new one. Changing your password signs you out on your other devices.";

/// What the change-password form shows besides the password fields.
pub struct ChangePasswordForm<'a> {
    pub email: &'a str,
    /// Unexpired personal access tokens. The delete-tokens checkbox appears only when this is above 0.
    pub token_count: u64,
    /// Whether the delete-tokens checkbox is ticked, kept across a 422 response.
    pub revoke_tokens: bool,
}

const CHANGE_PASSWORD_INPUTS: [PasswordInput; 3] = [
    PasswordInput {
        name: "current_password",
        id: "change-password-current",
        label: "Current password",
        autocomplete: "current-password",
        hint: None,
        enforce_length: false,
        confirms: None,
    },
    PasswordInput {
        name: "new_password",
        id: "change-password-new",
        label: "New password",
        autocomplete: "new-password",
        hint: Some(PASSWORD_LENGTH_HINT),
        enforce_length: true,
        confirms: None,
    },
    PasswordInput {
        name: "confirm_password",
        id: "change-password-confirm",
        label: "Confirm new password",
        autocomplete: "new-password",
        hint: None,
        enforce_length: false,
        confirms: Some("change-password-new"),
    },
];

/// The change-password fields. The form carries no buttons: the dialog and the
/// standalone page each render their own Cancel control and point the submit
/// button at this form, so an HTMX 422 response can replace only the form.
/// Passwords are never echoed back; on errors the first invalid field gets focus.
pub fn render_change_password_form(
    form: &ChangePasswordForm<'_>,
    csrf_token: &str,
    errors: &BTreeMap<String, Vec<String>>,
) -> Markup {
    let focus_field = first_invalid_input(&CHANGE_PASSWORD_INPUTS, errors);
    let disabled_elt = format!("#{CHANGE_PASSWORD_SUBMIT_ID}");

    maud! {
        form
            id=(CHANGE_PASSWORD_FORM_ID)
            method="post"
            action=(crate::routes::settings::update_password())
            hx-post=(crate::routes::settings::update_password())
            hx-swap="outerHTML"
            hx-disabled-elt=(disabled_elt)
            data-password-form=""
            class="form grid gap-4"
        {
            input type="hidden" name="csrf_token" value=(csrf_token);
            // Unnamed, so it is never submitted. Password managers use it to file
            // the new password under this account.
            input type="text" autocomplete="username" value=(form.email) readonly hidden;
            @for input in &CHANGE_PASSWORD_INPUTS {
                (render_password_input(input, errors, input.name == focus_field))
            }
            @if form.token_count > 0 {
                (render_revoke_tokens_checkbox(
                    "change-password-revoke-tokens",
                    form.token_count,
                    form.revoke_tokens,
                ))
            }
            p class="text-sm text-muted-foreground" {
                a
                    href=(crate::routes::password_resets::show_forgot())
                    class="underline underline-offset-4 hover:text-foreground"
                {
                    "Forgot your current password?"
                }
            }
        }
    }
}

fn render_change_password_submit() -> Markup {
    maud! {
        button
            id=(CHANGE_PASSWORD_SUBMIT_ID)
            type="submit"
            form=(CHANGE_PASSWORD_FORM_ID)
            class="btn w-full sm:w-auto"
        {
            "Change password"
        }
    }
}

/// Modal opened by the Account page's Change password link. Without JavaScript
/// the link opens `GET /account/password` instead.
pub fn render_change_password_dialog(form: &ChangePasswordForm<'_>, csrf_token: &str) -> Markup {
    maud! {
        dialog
            id=(CHANGE_PASSWORD_DIALOG_ID)
            aria-labelledby="change-password-dialog-title"
            aria-describedby="change-password-dialog-desc"
            class="bc-confirm-dialog"
        {
            header class="bc-confirm-dialog-header" {
                h2
                    id="change-password-dialog-title"
                    class="text-base font-semibold tracking-[-0.015em] text-foreground pt-0.5"
                {
                    "Change password"
                }
                form method="dialog" class="m-0 shrink-0" {
                    button
                        type="submit"
                        class="bc-confirm-dialog-close"
                        aria-label="Cancel password change"
                    {
                        (icon_close("h-4 w-4"))
                    }
                }
            }
            div class="bc-confirm-dialog-body space-y-4" {
                p id="change-password-dialog-desc" class="text-sm text-muted-foreground" {
                    (CHANGE_PASSWORD_NOTE)
                }
                (render_change_password_form(form, csrf_token, &BTreeMap::new()))
            }
            footer class="bc-confirm-dialog-footer" {
                form method="dialog" class="m-0" {
                    button type="submit" class="btn-outline w-full sm:w-auto" { "Cancel" }
                }
                (render_change_password_submit())
            }
        }
    }
}

/// Full change-password page for `GET /account/password` and for 422 responses
/// to standard (non-HTMX) form submissions.
pub async fn render_change_password_page(
    ctx: &AppCtx,
    jar: &CookieJar,
    session: &Session,
    flash: Option<&Flash>,
    form: &ChangePasswordForm<'_>,
    errors: &BTreeMap<String, Vec<String>>,
) -> Markup {
    let current_org = load_optional_organization(ctx, jar, Some(session)).await;
    let brand = load_brand_for_viewer(ctx, current_org.as_ref()).await;
    let theme = resolve_theme(ctx, jar);
    let csrf_token = html::action_token(
        &ctx.auth,
        &session.id,
        &axum::http::Method::POST,
        crate::routes::settings::update_password(),
    );

    let body = maud! {
        section class="mx-auto max-w-xl space-y-5" {
            article class="card min-w-0" {
                header class="space-y-1" {
                    h1 class="text-xl font-semibold tracking-[-0.02em] text-foreground" {
                        "Change password"
                    }
                    p { (CHANGE_PASSWORD_NOTE) }
                }
                section class="space-y-5" {
                    (render_change_password_form(form, &csrf_token, errors))
                    div class="flex flex-col-reverse sm:flex-row sm:items-center sm:justify-end gap-2.5 pt-2 border-t border-border" {
                        a
                            href=(crate::routes::settings::show_settings())
                            class="btn-outline w-full sm:w-auto"
                        {
                            "Cancel"
                        }
                        (render_change_password_submit())
                    }
                }
            }
        }
    };

    shell_themed(
        ctx,
        &brand,
        &ShellNav::new(
            Some(session),
            current_org.as_ref(),
            crate::routes::settings::edit_password(),
        ),
        theme,
        "Change password",
        flash,
        body,
    )
}
