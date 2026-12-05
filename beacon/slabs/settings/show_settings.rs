use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{render_subscriber_row, SubscriberRow};

pub fn slab() -> SlabDef {
    SlabDef::get("/settings", handle)
        .name("settings.show_settings")
        .summary("Admin settings page for branding, logo, webhooks, API tokens, and subscribers")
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

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_admin(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = crate::discovered_slabs::_layout::resolve_theme(&ctx, &jar);

    let brand = crate::discovered_slabs::_layout::load_brand(&ctx).await;

    let webhooks: Vec<WebhookSummary> = sqlx::query_as(
        "SELECT id, name, url, subscribed_actions_json, active, created_at
         FROM slabs_webhooks
         WHERE scope_id = 'global'
         ORDER BY created_at DESC",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let (confirmed_subscribers,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM subscribers WHERE confirmed = 1")
            .fetch_one(ctx.db.reader())
            .await?;

    let (pending_subscribers,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM subscribers WHERE confirmed = 0")
            .fetch_one(ctx.db.reader())
            .await?;

    let total_subscribers = confirmed_subscribers + pending_subscribers;
    let now = ctx.clock.now();

    let subscribers: Vec<SubscriberRow> = sqlx::query_as(
        "SELECT id, email, confirmed, created_at, confirmed_at, invitation_sent_at
         FROM subscribers
         ORDER BY confirmed ASC, created_at DESC
         LIMIT 200",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let body = maud! {
        section class="space-y-7" {
            header class="space-y-1" {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Settings" }
                p class="text-sm text-muted-foreground" {
                    "Configure status page branding, webhooks, API tokens, and subscribers."
                }
            }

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
                        p { "Upload a PNG, JPEG, WebP, or GIF image. Beacon resizes it to a 128x128 PNG." }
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

            article class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Outgoing webhooks" }
                    p {
                        "Receive HMAC-SHA256 signed event payloads via "
                        code class="break-all font-mono" { "POST " (crate::routes::webhooks::register_webhook()) }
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
                                value="incident.created,incident.resolved,incident.escalated"
                                class="input w-full";
                        }
                        button type="submit" class="btn-outline w-full sm:w-auto justify-self-start" {
                            "Register webhook"
                        }
                        div id="webhook-form-result" role="status" aria-live="polite" class="empty:hidden" {}
                    }
                }
            }

            article class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Personal access tokens" }
                    p {
                        "Issue scoped Bearer tokens via "
                        code class="break-all font-mono" { "POST " (crate::routes::auth::create_api_token()) }
                        " for CI and automation."
                    }
                }
                section {
                    form
                        method="post"
                        action=(crate::routes::auth::create_api_token())
                        data-json-form="true"
                        data-result-target="token-form-result"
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
                        div id="token-form-result" role="status" aria-live="polite" class="empty:hidden" {}
                    }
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
                                        th class="text-right" { "Action" }
                                    }
                                }
                                tbody id="subscribers-tbody" {
                                    @for sub in &subscribers {
                                        (render_subscriber_row(sub, now))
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
    };

    Ok((
        jar,
        crate::discovered_slabs::_layout::shell_themed(
            &ctx,
            &brand,
            Some(&session),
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
    async fn requires_admin_and_renders_settings_forms() {
        let app = crate::test_app().await;

        // Unauthenticated -> 401
        app.get("/settings").await.assert_unauthorized();

        // Non-admin -> 403
        let member_cookie = app.acting_as("usr_member", "member").await;
        app.get_with_cookie("/settings", &member_cookie)
            .await
            .assert_forbidden();

        // Admin -> 200 with branding, logo upload, webhooks, tokens, subscribers card, and floating bug widget (outside <main>)
        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        let res = app.get_with_cookie("/settings", &admin_cookie).await;
        res.assert_ok()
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

        let html = res.text();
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
        assert!(
            subscribers_pos > tokens_pos,
            "subscribers card must appear at the bottom of the settings page"
        );
        assert!(
            !main_html[..tokens_pos].contains("confirmed subscribers"),
            "loose subscriber pills must not appear in the page header"
        );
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
    }
}
