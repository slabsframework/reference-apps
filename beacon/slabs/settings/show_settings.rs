use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{format_timestamp, render_subscriber_row, SubscriberRow};
use crate::discovered_slabs::_organizations::{
    load_optional_organization, webhook_scope_for_org, MAX_PERSONAL_ACCESS_TOKENS,
};

use super::_helpers::{
    load_account_organizations, render_delete_account_dialog, DeleteAccountImpact,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/settings", handle)
        .name("settings.show_settings")
        .summary("Settings page for branding, logo, webhooks, API tokens, and subscribers")
}

#[derive(Debug, sqlx::FromRow)]
struct WebhookSummary {
    id: String,
    name: String,
    url: String,
    subscribed_actions_json: String,
    active: bool,
    created_at: String,
}

#[derive(Debug, sqlx::FromRow)]
struct TokenSummary {
    id: String,
    description: String,
    permission: String,
    created_at: String,
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let current_org = load_optional_organization(&ctx, &jar, Some(&session)).await;
    let has_org = current_org.is_some();
    let can_administer = current_org
        .as_ref()
        .is_some_and(crate::discovered_slabs::_organizations::CurrentOrganization::can_administer);
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = crate::discovered_slabs::_layout::resolve_theme(&ctx, &jar);

    let brand = match current_org.as_ref() {
        Some(org) => crate::discovered_slabs::_layout::load_brand_for_org(&ctx, org).await,
        None => crate::discovered_slabs::_layout::Brand::default(),
    };

    let webhooks: Vec<WebhookSummary> = if let Some(org) = current_org.as_ref() {
        sqlx::query_as(
            "SELECT id, name, url, subscribed_actions_json, active, created_at
             FROM slabs_webhooks
             WHERE scope_id = ?
             ORDER BY created_at DESC",
        )
        .bind(webhook_scope_for_org(&org.id))
        .fetch_all(ctx.db.reader())
        .await?
    } else {
        Vec::new()
    };

    let now = ctx.clock.now();
    let now_rfc = ctx.clock.now_rfc3339();
    let tokens: Vec<TokenSummary> = if has_org {
        sqlx::query_as(
            "SELECT id, description, permission, created_at
             FROM slabs_access_tokens
             WHERE user_id = ? AND (expires_at IS NULL OR expires_at > ?)
             ORDER BY created_at DESC",
        )
        .bind(&session.user_id)
        .bind(&now_rfc)
        .fetch_all(ctx.db.reader())
        .await?
    } else {
        Vec::new()
    };
    let token_count = i64::try_from(tokens.len()).unwrap_or(0);
    let at_token_limit = token_count >= MAX_PERSONAL_ACCESS_TOKENS;

    let (confirmed_subscribers, pending_subscribers, subscribers): (i64, i64, Vec<SubscriberRow>) =
        if let Some(org) = current_org.as_ref() {
            let (confirmed,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM subscribers WHERE organization_id = ? AND confirmed = 1",
            )
            .bind(&org.id)
            .fetch_one(ctx.db.reader())
            .await?;

            let (pending,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM subscribers WHERE organization_id = ? AND confirmed = 0",
            )
            .bind(&org.id)
            .fetch_one(ctx.db.reader())
            .await?;

            let rows: Vec<SubscriberRow> = sqlx::query_as(
                "SELECT id, email, confirmed, created_at, confirmed_at, invitation_sent_at
                 FROM subscribers
                 WHERE organization_id = ?
                 ORDER BY confirmed ASC, created_at DESC
                 LIMIT 200",
            )
            .bind(&org.id)
            .fetch_all(ctx.db.reader())
            .await?;

            (confirmed, pending, rows)
        } else {
            (0, 0, Vec::new())
        };

    let total_subscribers = confirmed_subscribers + pending_subscribers;
    let account_orgs = load_account_organizations(ctx.db.reader(), &session.user_id).await?;
    let delete_impact = DeleteAccountImpact::from_organizations(account_orgs);
    let csrf_token = html::csrf_token(&ctx.auth, &session.id);

    let subtitle = if !has_org {
        "Manage your account or open Organizations to create one."
    } else if can_administer {
        "Configure status page branding, webhooks, API tokens, and subscribers."
    } else {
        "Create personal access tokens and view outgoing webhooks and subscribers."
    };

    let body = maud! {
        section class="space-y-7" {
            header class="space-y-1" {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Settings" }
                p class="text-sm text-muted-foreground" {
                    (subtitle)
                }
            }

            @if !has_org {
                article id="no-organization-card" class="card min-w-0" {
                    header {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "No organization" }
                        p { "You do not belong to an organization right now. Open Organizations to create one or wait for an invitation." }
                    }
                    section {
                        a href=(crate::routes::organizations::list_organizations()) class="btn-outline w-full sm:w-auto" {
                            "Open organizations"
                        }
                    }
                }
            }

            @if can_administer {
                div class="grid gap-5 md:grid-cols-2" {
                    article class="card min-w-0" {
                        header {
                            h2 class="text-base font-semibold tracking-[-0.015em]" { "Site branding" }
                            p { "Customize the title and tagline displayed across your public status page." }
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

            @if has_org {
            article class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Outgoing webhooks" }
                    p {
                        @if !has_org {
                article id="no-organization-card" class="card min-w-0" {
                    header {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "No organization" }
                        p { "You do not belong to an organization right now. Open Organizations to create one or wait for an invitation." }
                    }
                    section {
                        a href=(crate::routes::organizations::list_organizations()) class="btn-outline w-full sm:w-auto" {
                            "Open organizations"
                        }
                    }
                }
            }

            @if can_administer {
                            "Receive HMAC-SHA256 signed event payloads via "
                            code class="break-all font-mono" { "POST " (crate::routes::webhooks::register_webhook()) }
                            ". "
                        } @else {
                            "HMAC-SHA256 signed event callbacks registered for this status page. "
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
                                }
                            }
                            tbody id="webhooks-tbody" {
                                @for hook in &webhooks {
                                    tr data-webhook-id=(hook.id) {
                                        td class="font-medium" { (hook.name) }
                                        td { code class="text-xs font-mono break-all" { (hook.url) } }
                                        td { code class="text-xs font-mono break-all" { (hook.subscribed_actions_json) } }
                                        td {
                                            @if hook.active {
                                                span class="status-pill pill-up" { "Active" }
                                            } @else {
                                                span class="status-pill pill-pending" { "Paused" }
                                            }
                                            span class="sr-only" { (hook.created_at) }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    @if !has_org {
                article id="no-organization-card" class="card min-w-0" {
                    header {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "No organization" }
                        p { "You do not belong to an organization right now. Open Organizations to create one or wait for an invitation." }
                    }
                    section {
                        a href=(crate::routes::organizations::list_organizations()) class="btn-outline w-full sm:w-auto" {
                            "Open organizations"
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

            article class="card min-w-0" {
                header {
                    div class="flex flex-wrap items-start justify-between gap-3" {
                        div class="space-y-0.5 min-w-0" {
                            h2 class="text-base font-semibold tracking-[-0.015em]" { "Personal access tokens" }
                            p {
                                "Issue up to " (MAX_PERSONAL_ACCESS_TOKENS) " scoped Bearer tokens via "
                                code class="break-all font-mono" { "POST " (crate::routes::auth::create_api_token()) }
                                " for CI and automation. "
                                a href=(format!("{}#api-endpoints", crate::routes::docs::show_docs())) class="underline underline-offset-4 hover:text-foreground" { "Read API docs" }
                                "."
                            }
                        }
                        span id="token-count-pill" class="status-pill pill-pending" {
                            span id="token-count" class="font-mono" { (token_count) }
                            " of " (MAX_PERSONAL_ACCESS_TOKENS) " tokens"
                        }
                    }
                }
                section class="space-y-4" {
                    div id="tokens-table-wrap" class=(if tokens.is_empty() { "overflow-x-auto hidden" } else { "overflow-x-auto" }) {
                        table class="table w-full text-sm" {
                            thead {
                                tr {
                                    th { "Description" }
                                    th { "Permission" }
                                    th { "Created" }
                                }
                            }
                            tbody id="tokens-tbody" {
                                @for token in &tokens {
                                    tr data-token-id=(token.id) {
                                        td class="font-medium break-words" { (token.description) }
                                        td {
                                            @if token.permission == "write" {
                                                span class="status-pill pill-pending" { "Read and write" }
                                            } @else {
                                                span class="status-pill pill-up" { "Read-only" }
                                            }
                                        }
                                        td class="text-xs text-muted-foreground" { (format_timestamp(&token.created_at)) }
                                    }
                                }
                            }
                        }
                    }
                    p id="token-limit-notice" class="text-sm text-muted-foreground" hidden[!at_token_limit] {
                        "You have reached the limit of " (MAX_PERSONAL_ACCESS_TOKENS) " personal access tokens."
                    }
                    form
                        id="token-create-form"
                        method="post"
                        action=(crate::routes::auth::create_api_token())
                        data-json-form="true"
                        data-result-target="token-form-result"
                        data-token-table="tokens-tbody"
                        data-token-limit=(MAX_PERSONAL_ACCESS_TOKENS)
                        hidden[at_token_limit]
                        class="form grid gap-4 max-w-2xl"
                    {
                        div class="grid gap-1.5" {
                            label for="token-description" class="label" { "Token description" }
                            input
                                id="token-description"
                                name="description"
                                type="text"
                                autocomplete="off"
                                required
                                placeholder="GitHub Actions deploy check"
                                class="input w-full";
                        }
                        div class="grid gap-1.5" {
                            label for="token-permission" class="label" { "Permission" }
                            select id="token-permission" name="permission" class="select w-full" {
                                option value="read" { "Read-only" }
                                option value="write" { "Read and write" }
                            }
                        }
                        button type="submit" class="btn-outline w-full sm:w-auto justify-self-start" {
                            "Create API token"
                        }
                    }
                    div id="token-form-result" role="status" aria-live="polite" class="empty:hidden" {}
                }
            }

            article id="subscribers-card" class="card min-w-0" {
                header {
                    div class="flex flex-wrap items-start justify-between gap-3" {
                        div class="space-y-0.5 min-w-0" {
                            h2 class="text-base font-semibold tracking-[-0.015em]" { "Subscribers" }
                            p {
                                "Email recipients for status alerts. Confirmation links expire after 48 hours."
                            }
                        }
                        div class="flex flex-wrap items-center gap-2" {
                            span class="status-pill pill-up" {
                                span class="font-mono" { (confirmed_subscribers) }
                                " confirmed"
                            }
                            span class="status-pill pill-pending" {
                                span class="font-mono" { (pending_subscribers) }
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
                                        @if !has_org {
                article id="no-organization-card" class="card min-w-0" {
                    header {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "No organization" }
                        p { "You do not belong to an organization right now. Open Organizations to create one or wait for an invitation." }
                    }
                    section {
                        a href=(crate::routes::organizations::list_organizations()) class="btn-outline w-full sm:w-auto" {
                            "Open organizations"
                        }
                    }
                }
            }

            @if can_administer {
                                            th class="text-right" { "Action" }
                                        }
                                    }
                                }
                                tbody id="subscribers-tbody" {
                                    @for sub in &subscribers {
                                        (render_subscriber_row(sub, now, can_administer))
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
            }

            article id="delete-account-card" class="card bc-danger-card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Delete account" }
                    p {
                        @match delete_impact.sole_member_orgs.as_slice() {
                            [] => {
                                "Permanently delete your account, active sessions, and personal access tokens. This action cannot be undone."
                            }
                            [sole_org] => {
                                "Permanently delete your account, active sessions, and personal access tokens. You are the only member left in "
                                strong class="text-foreground" { (sole_org.name) }
                                ", so deleting your account also deletes that organization and its monitors. This action cannot be undone."
                            }
                            sole_orgs => {
                                "Permanently delete your account, active sessions, and personal access tokens. You are the only member left in "
                                (sole_orgs.len())
                                " organizations, so deleting your account also deletes them and their monitors. This action cannot be undone."
                            }
                        }
                    }
                }
                section {
                    a
                        id="delete-account-trigger"
                        href=(crate::routes::settings::confirm_delete_account())
                        data-dialog-open="delete-account-dialog"
                        class="btn-destructive w-full sm:w-auto"
                    {
                        "Delete account"
                    }
                    (render_delete_account_dialog(&delete_impact, &csrf_token))
                }
            }
        }
    };

    Ok((
        jar,
        crate::discovered_slabs::_layout::shell_themed(
            &ctx,
            &brand,
            &crate::discovered_slabs::_layout::ShellNav::new(
                Some(&session),
                current_org.as_ref(),
                crate::routes::settings::show_settings(),
            ),
            theme,
            "Settings",
            flash.as_ref(),
            body,
        ),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;
    use std::time::Duration;

    #[tokio::test]
    async fn admins_see_all_settings_and_members_only_see_tokens_and_subscribers() {
        let app = crate::test_app().await;

        app.get("/settings").await.assert_unauthorized();

        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        let admin_res = app.get_with_cookie("/settings", &admin_cookie).await;
        admin_res
            .assert_ok()
            .assert_contains("Site branding")
            .assert_contains("/settings/logo")
            .assert_contains("enctype=\"multipart/form-data\"")
            .assert_contains("/api/webhooks")
            .assert_contains("/api/tokens")
            .assert_contains("id=\"subscribers-card\"")
            .assert_contains("No subscribers yet.")
            .assert_contains("data-bug-widget")
            .assert_contains("data-bug-dialog")
            .assert_contains("data-bug-trigger")
            .assert_contains("data-bug-close")
            .assert_contains("/support/report_bug")
            .assert_contains("slabs/_layout.rs");

        let html = admin_res.text();
        let main_start = html
            .find("<main id=\"main-content\"")
            .expect("main element");
        let main_end = html[main_start..].find("</main>").expect("closing main");
        let main_html = &html[main_start..main_start + main_end];
        assert!(
            !main_html.contains("/support/report_bug"),
            "bug report form must live in the floating widget, not inside settings <main>"
        );
        assert!(
            !html.contains("slabs/settings/show_settings.rs"),
            "settings page must no longer embed its own inline bug report form"
        );

        let tokens_pos = main_html
            .find("Personal access tokens")
            .expect("tokens card");
        let subscribers_pos = main_html
            .find("id=\"subscribers-card\"")
            .expect("subscribers card");
        let delete_pos = main_html
            .find("id=\"delete-account-card\"")
            .expect("delete account card");
        assert!(
            subscribers_pos > tokens_pos,
            "subscribers card must appear below tokens card"
        );
        assert!(
            delete_pos > subscribers_pos,
            "delete account card must appear at the bottom of the settings page"
        );
        assert!(
            !main_html[..tokens_pos].contains("confirmed subscribers"),
            "loose subscriber pills must not appear in the page header"
        );
        assert!(main_html.contains("id=\"delete-account-trigger\""));
        assert!(main_html.contains("data-dialog-open=\"delete-account-dialog\""));
        assert!(main_html.contains("id=\"delete-account-dialog\""));
        assert!(main_html.contains("action=\"/settings/account/delete\""));
        assert!(main_html.contains("This action is permanent and cannot be undone."));

        app.ctx
            .webhooks
            .register(
                "global",
                "Ops Slack",
                "https://hooks.example.com/ops",
                &["incident.created".to_string()],
            )
            .await
            .unwrap();

        let member_cookie = app.acting_as("usr_member", "member").await;
        let member_res = app.get_with_cookie("/settings", &member_cookie).await;
        member_res
            .assert_ok()
            .assert_contains("Outgoing webhooks")
            .assert_contains("Ops Slack")
            .assert_contains("https://hooks.example.com/ops")
            .assert_contains("Personal access tokens")
            .assert_contains("/api/tokens")
            .assert_contains("id=\"subscribers-card\"")
            .assert_contains("id=\"delete-account-card\"")
            .assert_contains("id=\"delete-account-dialog\"");
        let member_html = member_res.text();
        assert!(!member_html.contains("Site branding"));
        assert!(!member_html.contains("/settings/logo"));
        assert!(!member_html.contains("/api/webhooks"));
        assert!(!member_html.contains("Register webhook"));
        assert!(!member_html.contains("id=\"webhook-name\""));
    }

    #[tokio::test]
    async fn hides_token_form_when_user_reaches_three_token_limit() {
        let app = crate::test_app().await;
        let member_cookie = app.acting_as("usr_member", "member").await;

        for idx in 1..=3 {
            app.ctx
                .auth
                .issue_access_token("usr_member", "member", &format!("Token {idx}"), "read")
                .await
                .unwrap();
        }

        let res = app.get_with_cookie("/settings", &member_cookie).await;
        res.assert_ok()
            .assert_contains("id=\"token-count\" class=\"font-mono\">3</span> of 3 tokens")
            .assert_contains("You have reached the limit of 3 personal access tokens.")
            .assert_contains("Token 1")
            .assert_contains("Token 3");
        let html = res.text();
        assert!(html.contains("id=\"token-create-form\""));
        assert!(html.contains("data-token-limit=\"3\" hidden"));
    }

    #[tokio::test]
    async fn renders_subscribers_card_with_status_expiry_and_resend_action() {
        let app = crate::test_app().await;
        let t0 = app.ctx.clock.now_rfc3339();
        let expired_id = id::new("sub");
        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at, invitation_sent_at)
             VALUES (?, ?, 0, ?, ?)",
        )
        .bind(&expired_id)
        .bind("expired@example.com")
        .bind(&t0)
        .bind(&t0)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Advance past the 48-hour expiry window before adding an active pending and confirmed subscriber
        app.advance_time(Duration::from_secs(49 * 3600));
        let t1 = app.ctx.clock.now_rfc3339();

        let active_pending_id = id::new("sub");
        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at, invitation_sent_at)
             VALUES (?, ?, 0, ?, ?)",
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
            "INSERT INTO subscribers (id, email, confirmed, created_at, confirmed_at, invitation_sent_at)
             VALUES (?, ?, 1, ?, ?, ?)",
        )
        .bind(&confirmed_id)
        .bind("confirmed@example.com")
        .bind(&t1)
        .bind(&t1)
        .bind(&t1)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        let res = app.get_with_cookie("/settings", &admin_cookie).await;
        res.assert_ok();

        let html = res.text();
        let card_start = html
            .find("id=\"subscribers-card\"")
            .expect("subscribers card");
        let card_html = &html[card_start..];

        assert!(card_html.contains("1</span> confirmed"));
        assert!(card_html.contains("2</span> pending"));

        // Expired pending row shows Invitation expired and Resend invitation button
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

        // Active pending row shows Pending + Expires + Resend invitation, not Invitation expired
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

        // Confirmed row shows Confirmed and no Resend invitation button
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

        // Non-admin members can view subscribers, without the resend action column
        let member_cookie = app.acting_as("usr_member", "member").await;
        let member_res = app.get_with_cookie("/settings", &member_cookie).await;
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
    async fn delete_account_modal_warns_sole_members_about_organization_deletion() {
        let app = crate::test_app().await;

        // Member in a shared organization does not get the sole-member organization warning
        let member_cookie = app.acting_as("usr_member", "member").await;
        let shared_html = app
            .get_with_cookie("/settings", &member_cookie)
            .await
            .assert_ok()
            .text();
        assert!(shared_html.contains("Delete your account?"));
        assert!(shared_html.contains("Delete account permanently"));
        assert!(!shared_html.contains("Your organization will also be deleted."));

        // Sole member of one organization sees that organization named in the warning modal
        let signup = app
            .post_form(
                "/signup",
                "name=North+Ops&email=north@example.com&password=strong-password-1",
            )
            .await;
        let solo_cookie = signup.session_cookie().expect("solo session");
        let solo_html = app
            .get_with_cookie("/settings", &solo_cookie)
            .await
            .assert_ok()
            .text();
        assert!(solo_html.contains("Delete your account and organization?"));
        assert!(solo_html.contains("Your organization will also be deleted."));
        assert!(solo_html.contains("North's Organization"));
        assert!(solo_html.contains("Delete account and organization"));

        // Sole member of two organizations sees both listed in the warning modal
        let (user_id,): (String,) =
            sqlx::query_as("SELECT id FROM users WHERE email = 'north@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let second_org_id = id::new("org");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'South Ops', 'south-ops', ?)",
        )
        .bind(&second_org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) VALUES (?, ?, 'admin', ?)",
        )
        .bind(&second_org_id)
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let multi_solo_html = app
            .get_with_cookie("/settings", &solo_cookie)
            .await
            .assert_ok()
            .text();
        assert!(multi_solo_html.contains("Delete your account and organizations?"));
        assert!(multi_solo_html.contains("These organizations will also be deleted."));
        assert!(multi_solo_html.contains("North's Organization"));
        assert!(multi_solo_html.contains("South Ops"));
        assert!(multi_solo_html.contains("Delete account and organizations"));
    }

    #[tokio::test]
    async fn zero_organization_user_sees_account_only_settings_without_org_data() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let user_id = id::new("usr");
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at) \
             VALUES (?, 'limbo@example.com', 'Limbo User', 'hash', 'member', ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Seed a subscriber and webhook to ensure they are never exposed to 0-org users
        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at, confirmed_at) \
             VALUES (?, 'secret-sub@example.com', 1, ?, ?)",
        )
        .bind(id::new("sub"))
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        app.ctx
            .webhooks
            .register(
                "global",
                "Secret Hook",
                "https://hooks.example.com/secret",
                &["incident.created".to_string()],
            )
            .await
            .unwrap();

        let cookie = app.acting_as(&user_id, "member").await;
        let res = app.get_with_cookie("/settings", &cookie).await;
        res.assert_ok()
            .assert_contains("id=\"no-organization-card\"")
            .assert_contains("Open organizations")
            .assert_contains("id=\"delete-account-card\"")
            .assert_contains("id=\"delete-account-dialog\"")
            .assert_contains("href=\"/organizations\"");

        let html = res.text();
        assert!(!html.contains("Site branding"));
        assert!(!html.contains("Outgoing webhooks"));
        assert!(!html.contains("Secret Hook"));
        assert!(!html.contains("Personal access tokens"));
        assert!(!html.contains("id=\"subscribers-card\""));
        assert!(!html.contains("secret-sub@example.com"));
        assert!(!html.contains("href=\"/monitors\""));
        assert!(!html.contains("href=\"/docs\""));
    }

    #[tokio::test]
    async fn new_organization_settings_do_not_leak_default_org_webhooks_or_subscribers() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        app.ctx
            .webhooks
            .register(
                "global",
                "Probes Default Hook",
                "https://hooks.example.com/default",
                &["incident.created".to_string()],
            )
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, confirmed_at)
             VALUES (?, 'org_beacon', 'probes-watcher@example.com', 1, ?, ?)",
        )
        .bind(id::new("sub"))
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let signup = app
            .post_form(
                "/signup",
                "name=Nora+Ops&email=nora@example.com&password=strong-password-1",
            )
            .await;
        let nora_cookie = signup.session_cookie().expect("session cookie");

        let nora_settings = app.get_with_cookie("/settings", &nora_cookie).await;
        nora_settings
            .assert_ok()
            .assert_contains("value=\"Nora's Organization\"")
            .assert_contains("nora@example.com");
        let html = nora_settings.text();
        assert!(!html.contains("Probes Default Hook"));
        assert!(!html.contains("probes-watcher@example.com"));
    }
}
