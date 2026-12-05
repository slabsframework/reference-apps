use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/settings", handle)
        .name("settings.show_settings")
        .summary("Admin settings page for branding, logo, webhooks, tokens, and bug reports")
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

    let body = maud! {
        section class="space-y-8" {
            header class="flex flex-wrap items-center justify-between gap-4 border-b border-border pb-4" {
                div class="space-y-1" {
                    h1 class="text-2xl font-semibold tracking-tight" { "Settings" }
                    p class="text-sm text-muted-foreground" {
                        "Configure status page branding, webhooks, API tokens, and bug reports."
                    }
                }
                div class="flex flex-wrap items-center gap-2 text-xs" {
                    span class="badge" data-variant="secondary" {
                        (confirmed_subscribers) " confirmed subscribers"
                    }
                    span class="badge" data-variant="outline" {
                        (pending_subscribers) " pending"
                    }
                }
            }

            div class="grid gap-6 md:grid-cols-2" {
                article class="card accent-blue p-5 space-y-4 min-w-0" {
                    div class="space-y-1" {
                        h2 class="text-lg font-medium" { "Site branding" }
                        p class="text-sm text-muted-foreground" {
                            "Customize the title and tagline displayed across your public status page."
                        }
                    }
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

                article class="card accent-violet p-5 space-y-4 min-w-0" {
                    div class="space-y-1" {
                        h2 class="text-lg font-medium" { "Brand logo" }
                        p class="text-sm text-muted-foreground" {
                            "Upload a PNG, JPEG, WebP, or GIF image. Beacon resizes it to a 128x128 PNG."
                        }
                    }
                    @if let Some(ref blob_id) = brand.logo_blob_id {
                        div class="flex flex-wrap items-center gap-3 min-w-0" {
                            img
                                src=(crate::routes::status::serve_logo(blob_id))
                                alt=(brand.site_name)
                                width="48"
                                height="48"
                                class="h-12 w-12 rounded-md border border-border object-cover shrink-0";
                            span class="text-xs text-muted-foreground break-all" { "Current logo (" (blob_id) ")" }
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

            article class="card accent-emerald p-5 space-y-4 min-w-0" {
                div class="space-y-1" {
                    h2 class="text-lg font-medium" { "Outgoing webhooks" }
                    p class="text-sm text-muted-foreground" {
                        "Receive HMAC-SHA256 signed event payloads via "
                        code class="break-all" { "POST " (crate::routes::webhooks::register_webhook()) }
                        "."
                    }
                }

                @if webhooks.is_empty() {
                    p class="text-sm text-muted-foreground" {
                        "No outgoing webhooks registered yet."
                    }
                } @else {
                    div class="overflow-x-auto" {
                        table class="table w-full text-sm" {
                            thead {
                                tr {
                                    th { "Name" }
                                    th { "Endpoint URL" }
                                    th { "Events" }
                                    th { "Status" }
                                }
                            }
                            tbody {
                                @for hook in &webhooks {
                                    tr data-webhook-id=(hook.id) {
                                        td class="font-medium" { (hook.name) }
                                        td { code class="text-xs break-all" { (hook.url) } }
                                        td { code class="text-xs break-all" { (hook.subscribed_actions_json) } }
                                        td {
                                            @if hook.active {
                                                span class="badge" data-variant="secondary" { "Active" }
                                            } @else {
                                                span class="badge" data-variant="outline" { "Paused" }
                                            }
                                            span class="sr-only" { (hook.created_at) }
                                        }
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
                    class="form grid gap-4 max-w-2xl pt-2 border-t border-border"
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

            article class="card accent-amber p-5 space-y-4 min-w-0" {
                div class="space-y-1" {
                    h2 class="text-lg font-medium" { "Personal access tokens" }
                    p class="text-sm text-muted-foreground" {
                        "Issue scoped Bearer tokens via "
                        code class="break-all" { "POST " (crate::routes::auth::create_api_token()) }
                        " for CI and automation."
                    }
                }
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

            article class="card accent-rose p-5 space-y-4 min-w-0" {
                div class="space-y-1" {
                    h2 class="text-lg font-medium" { "Report a bug" }
                    p class="text-sm text-muted-foreground" {
                        "Submit diagnostics and optional screenshots directly to the runtime incident inbox."
                    }
                }
                form
                    method="post"
                    action=(crate::routes::support::report_bug())
                    enctype="multipart/form-data"
                    class="form grid gap-4 w-full max-w-2xl"
                {
                    input type="hidden" name="source_file" value="slabs/settings/show_settings.rs";
                    div class="grid gap-1.5" {
                        label for="bug-report-title" class="label" { "Summary, optional" }
                        input
                            id="bug-report-title"
                            name="title"
                            type="text"
                            maxlength="200"
                            placeholder="Short summary of what went wrong"
                            class="input w-full";
                    }
                    div class="grid gap-1.5" {
                        label for="bug-report-description" class="label" { "What happened?" }
                        textarea
                            id="bug-report-description"
                            name="description"
                            required
                            minlength="3"
                            maxlength="4000"
                            rows="5"
                            placeholder="Describe what you expected and what happened instead."
                            class="textarea w-full" {}
                    }
                    div class="grid gap-1.5" {
                        label for="bug-report-attachments" class="label" {
                            "Attachments, up to 3 files"
                        }
                        input
                            id="bug-report-attachments"
                            name="attachments"
                            type="file"
                            multiple
                            accept="image/png,image/jpeg,image/webp,image/gif,video/mp4,video/webm,text/plain,.txt,.log"
                            aria-describedby="bug-report-attachments-hint"
                            class="input w-full";
                        p id="bug-report-attachments-hint" class="text-xs text-muted-foreground" {
                            "Accepted formats: PNG, JPEG, WebP, GIF, MP4, WebM, TXT, and LOG."
                        }
                    }
                    button type="submit" class="btn w-full sm:w-auto justify-self-start" {
                        "Submit bug report"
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

        // Admin -> 200 with branding, logo upload, webhooks, tokens, and bug report forms
        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        let res = app.get_with_cookie("/settings", &admin_cookie).await;
        res.assert_ok()
            .assert_contains("Site branding")
            .assert_contains("/settings/logo")
            .assert_contains("enctype=\"multipart/form-data\"")
            .assert_contains("/api/webhooks")
            .assert_contains("/api/tokens")
            .assert_contains("/support/report_bug")
            .assert_contains("slabs/settings/show_settings.rs");
    }
}
