use axum::extract::State;
use axum::http::{HeaderMap, Method};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    format_timestamp, load_brand, resolve_theme, shell_themed, ShellNav,
};
use crate::discovered_slabs::_webhooks::{webhook_reactivate_button, webhook_status};

pub fn slab() -> SlabDef {
    SlabDef::get("/settings", handle)
        .name("settings.show_settings")
        .summary("Manage site branding, team access, outgoing webhooks, subscribers, and profile")
}

#[derive(Debug, sqlx::FromRow)]
struct TeamMemberRow {
    id: String,
    name: String,
    email: String,
}

#[derive(Debug, sqlx::FromRow)]
struct PendingInviteRow {
    email: String,
    created_at: String,
}

#[derive(Debug, sqlx::FromRow)]
struct SubscriberRow {
    id: String,
    email: String,
    confirmed: i64,
    created_at: String,
}

async fn ensure_join_code(ctx: &AppCtx) -> SlabResult<String> {
    let existing: Option<(Option<String>,)> =
        sqlx::query_as("SELECT join_code FROM settings WHERE id = 'default'")
            .fetch_optional(ctx.db.reader())
            .await?;
    if let Some(code) = existing.and_then(|(c,)| c).filter(|s| !s.is_empty()) {
        return Ok(code);
    }
    let fresh = ctx.auth.generate_short_code(12);
    let now = ctx.clock.now_rfc3339();
    sqlx::query("UPDATE settings SET join_code = ?, updated_at = ? WHERE id = 'default'")
        .bind(&fresh)
        .bind(&now)
        .execute(ctx.db.writer())
        .await?;
    Ok(fresh)
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand(&ctx).await;
    let join_code = ensure_join_code(&ctx).await?;
    let join_url = ctx.public_url(Some(&headers), &crate::routes::team::show_join(&join_code));
    let rotate_join_token = html::action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        crate::routes::team::regenerate_join_code(),
    );

    let me: Option<(String, String)> = sqlx::query_as("SELECT name, email FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await?;
    let (my_name, my_email) = me.unwrap_or_else(|| ("Teammate".to_string(), String::new()));

    let members: Vec<TeamMemberRow> = sqlx::query_as(
        // slabs:allow-scan: single-tenant team table holds only a handful of teammates
        "SELECT id, name, email FROM users ORDER BY created_at ASC, email ASC",
    )
    .fetch_all(ctx.db.reader())
    .await?;
    let pending_invites: Vec<PendingInviteRow> = sqlx::query_as(
        "SELECT email, created_at FROM team_invitations WHERE accepted_at IS NULL ORDER BY created_at DESC",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let webhooks = ctx
        .webhooks
        .list_for_scope(crate::discovered_slabs::_webhooks::WEBHOOK_SCOPE)
        .await?;
    let subscribers: Vec<SubscriberRow> = sqlx::query_as(
        "SELECT id, email, confirmed, created_at FROM subscribers ORDER BY confirmed DESC, created_at DESC LIMIT 200",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let body = maud! {
        div class="space-y-7" {
            header class="space-y-1" {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Settings" }
                p class="text-sm text-muted-foreground" {
                    "Change your status page name, invite teammates, and manage alert webhooks."
                }
            }

            div class="grid gap-5 md:grid-cols-2" {
                article class="card min-w-0" {
                    header {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "Status page branding" }
                        p { "Set the name and tagline shown at the top of your status page." }
                    }
                    section {
                        form
                            method="post"
                            action=(crate::routes::settings::update_settings())
                            class="space-y-4"
                        {
                            div class="space-y-1.5" {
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
                            div class="space-y-1.5" {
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
                            button type="submit" class="btn-primary w-full sm:w-auto" { "Save branding" }
                        }
                    }
                }

                article class="card min-w-0" {
                    header {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "Brand logo" }
                        p { "Upload a PNG, JPEG, WebP, or GIF image. It resizes to a 128x128 PNG." }
                    }
                    section class="space-y-4" {
                        @if let Some(ref blob_id) = brand.logo_blob_id {
                            div class="flex items-center gap-3" {
                                img
                                    src=(crate::routes::status::serve_logo(blob_id))
                                    alt=(brand.site_name)
                                    width="48"
                                    height="48"
                                    class="h-12 w-12 rounded-md border border-border object-cover shrink-0";
                                span class="text-xs text-muted-foreground" { "Current logo" }
                            }
                        }
                        form
                            method="post"
                            action=(crate::routes::settings::upload_logo())
                            enctype="multipart/form-data"
                            class="space-y-4"
                        {
                            div class="space-y-1.5" {
                                label for="brand-logo" class="label" {
                                    @if brand.logo_blob_id.is_some() { "Replace logo" } @else { "Logo image" }
                                }
                                input
                                    id="brand-logo"
                                    name="logo"
                                    type="file"
                                    required
                                    accept="image/png,image/jpeg,image/webp,image/gif"
                                    class="input w-full";
                            }
                            button type="submit" class="btn-outline w-full sm:w-auto" {
                                @if brand.logo_blob_id.is_some() { "Replace logo" } @else { "Upload logo" }
                            }
                        }
                    }
                }
            }

            article id="team-card" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Team" }
                    p { "Everyone on the team can add monitors, post incident updates, and change settings." }
                }
                section class="space-y-5" {
                    div class="space-y-2" {
                        p class="text-xs font-medium text-muted-foreground" { "Shareable invite link" }
                        div class="flex flex-col sm:flex-row sm:items-center gap-2.5" {
                            input
                                id="team-join-url"
                                type="text"
                                readonly
                                value=(join_url)
                                aria-label="Shareable team invite link"
                                class="input w-full flex-1 min-w-0 font-mono text-xs";
                            div class="flex items-center gap-2 shrink-0" {
                                button
                                    type="button"
                                    class="btn-outline btn-sm flex-1 sm:flex-initial"
                                    data-copy-target="team-join-url"
                                    data-copied-label="Copied"
                                { "Copy link" }
                                form method="post" action=(crate::routes::team::regenerate_join_code()) class="m-0 flex-1 sm:flex-initial" {
                                    input type="hidden" name="csrf_token" value=(rotate_join_token);
                                    button type="submit" class="btn-outline btn-sm w-full sm:w-auto" { "New link" }
                                }
                            }
                        }
                    }

                    form
                        method="post"
                        action=(crate::routes::team::invite_member())
                        class="flex flex-col sm:flex-row gap-2.5 pt-2 border-t border-border"
                    {
                        label for="invite-email" class="sr-only" { "Teammate email" }
                        input
                            id="invite-email"
                            name="email"
                            type="email"
                            required
                            placeholder="teammate@company.com"
                            class="input flex-1 min-w-0";
                        button type="submit" class="btn-outline sm:w-auto" { "Invite by email" }
                    }

                    div class="divide-y divide-border border-t border-border" {
                        @for member in &members {
                            @let is_self = member.id == session.user_id;
                            @let remove_path = crate::routes::team::remove_member(&member.id);
                            @let remove_token = html::action_token(&ctx.auth, &session.id, &Method::POST, &remove_path);
                            div class="py-3 flex flex-wrap items-center justify-between gap-3 text-sm" {
                                div class="min-w-0 flex-1" {
                                    span class="font-medium text-foreground" { (member.name) }
                                    @if is_self {
                                        span class="text-xs text-muted-foreground ml-1.5" { "· You" }
                                    }
                                    p class="text-xs font-mono text-muted-foreground truncate" { (member.email) }
                                }
                                @if !is_self {
                                    form method="post" action=(remove_path) class="m-0" {
                                        input type="hidden" name="csrf_token" value=(remove_token);
                                        button type="submit" class="btn-outline btn-sm text-destructive" { "Remove" }
                                    }
                                }
                            }
                        }
                        @for inv in &pending_invites {
                            div class="py-3 flex flex-wrap items-center justify-between gap-3 text-sm" {
                                div class="min-w-0 flex-1" {
                                    p class="font-mono text-xs text-foreground truncate" { (inv.email) }
                                    p class="text-xs text-muted-foreground" { "Invited " (format_timestamp(&inv.created_at)) }
                                }
                                span class="status-pill pill-pending" { "Pending" }
                            }
                        }
                    }
                }
            }

            article id="webhooks-card" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Outgoing webhooks" }
                    p { "Send signed outage alerts to Slack, PagerDuty, or your own HTTPS URL." }
                }
                section class="space-y-5" {
                    @if !webhooks.is_empty() {
                        div class="divide-y divide-border" {
                            @for hook in &webhooks {
                                @let del_url = crate::routes::webhooks::delete_webhook(&hook.id);
                                @let del_headers = htmx::action_token_headers(&ctx.auth, &session.id, &Method::DELETE, &del_url);
                                div id=(format!("webhook-row-{}", hook.id)) class="py-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-3 text-sm" {
                                    div class="min-w-0 flex-1 space-y-1" {
                                        div class="flex flex-wrap items-center gap-2" {
                                            span class="font-medium text-foreground" { (hook.name) }
                                            (webhook_status(hook))
                                        }
                                        p class="font-mono text-xs break-all text-muted-foreground" { (hook.url) }
                                    }
                                    div class="flex flex-wrap items-center gap-2 shrink-0" {
                                        @if !hook.active {
                                            (webhook_reactivate_button(hook))
                                        }
                                        button
                                            type="button"
                                            class="btn-outline btn-sm text-destructive"
                                            hx-delete=(del_url)
                                            hx-headers=(del_headers)
                                            hx-swap="none"
                                        { "Delete" }
                                    }
                                }
                            }
                        }
                    } @else {
                        p class="text-sm text-muted-foreground" { "No outgoing webhooks yet." }
                    }

                    form
                        method="post"
                        action=(crate::routes::webhooks::register_webhook())
                        class="space-y-4 pt-4 border-t border-border max-w-2xl"
                    {
                        div class="grid gap-4 sm:grid-cols-2" {
                            div class="space-y-1.5" {
                                label for="webhook-name" class="label" { "Name" }
                                input id="webhook-name" name="name" type="text" required placeholder="Slack alerts" class="input w-full";
                            }
                            div class="space-y-1.5" {
                                label for="webhook-url" class="label" { "HTTPS URL" }
                                input id="webhook-url" name="url" type="url" required spellcheck="false" placeholder="https://hooks.example.com/status" class="input w-full";
                            }
                        }
                        fieldset class="space-y-2" {
                            legend class="label" { "Notify when" }
                            div class="flex flex-wrap gap-4 text-sm" {
                                label class="inline-flex items-center gap-2 cursor-pointer" {
                                    input type="checkbox" name="on_created" value="1" checked;
                                    span { "Incident opened" }
                                }
                                label class="inline-flex items-center gap-2 cursor-pointer" {
                                    input type="checkbox" name="on_updated" value="1" checked;
                                    span { "Incident updated" }
                                }
                                label class="inline-flex items-center gap-2 cursor-pointer" {
                                    input type="checkbox" name="on_resolved" value="1" checked;
                                    span { "Incident resolved" }
                                }
                            }
                        }
                        button type="submit" class="btn-outline w-full sm:w-auto" { "Add webhook" }
                    }
                }
            }

            article id="subscribers-card" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Email subscribers" }
                    p { "People who signed up on your status page for outage and recovery emails." }
                }
                section {
                    @if subscribers.is_empty() {
                        p class="text-sm text-muted-foreground" { "No subscribers yet." }
                    } @else {
                        div class="divide-y divide-border" {
                            @for sub in &subscribers {
                                @let remove_path = crate::routes::subscribers::remove_subscriber(&sub.id);
                                @let remove_token = html::action_token(&ctx.auth, &session.id, &Method::POST, &remove_path);
                                div class="py-3 flex flex-wrap items-center justify-between gap-3 text-sm" {
                                    div class="min-w-0 flex-1" {
                                        p class="font-mono text-xs text-foreground truncate" { (sub.email) }
                                        p class="text-xs text-muted-foreground" {
                                            @if sub.confirmed != 0 { "Confirmed" } @else { "Waiting for confirmation" }
                                            " · Joined " (format_timestamp(&sub.created_at))
                                        }
                                    }
                                    form method="post" action=(remove_path) class="m-0" {
                                        input type="hidden" name="csrf_token" value=(remove_token);
                                        button type="submit" class="btn-outline btn-sm text-destructive" { "Remove" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            article id="profile-card" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Your profile" }
                }
                section {
                    form
                        method="post"
                        action=(crate::routes::settings::update_profile())
                        class="space-y-4 max-w-md"
                    {
                        div class="space-y-1.5" {
                            label for="profile-name" class="label" { "Name" }
                            input id="profile-name" name="name" type="text" required minlength="2" maxlength="100" value=(my_name) class="input w-full";
                        }
                        div class="space-y-1" {
                            span class="label" { "Email" }
                            p class="text-sm font-mono text-muted-foreground" { (my_email) }
                        }
                        button type="submit" class="btn-outline w-full sm:w-auto" { "Save name" }
                    }
                }
            }
        }
    };

    let page = shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(Some(&session), crate::routes::settings::show_settings()),
        theme,
        "Settings",
        flash.as_ref(),
        body,
    );
    Ok((jar, page))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn renders_once_settings_page_without_raw_blob_ids_or_api_jargon() {
        let app = crate::test_app().await;
        app.get("/settings").await.assert_unauthorized();

        let cookie = app.acting_as("usr_1", "member").await;
        let html = app
            .get_with_cookie("/settings", &cookie)
            .await
            .assert_ok()
            .assert_contains("Status page branding")
            .assert_contains("Shareable invite link")
            .assert_contains("Incident opened")
            .assert_contains("Incident resolved")
            .text();
        assert!(!html.contains("POST /api/webhooks"));
        assert!(!html.contains("HMAC-SHA256"));
    }
}
