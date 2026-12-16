use axum::extract::State;
use axum::http::Method;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use super::_helpers::{format_expected_status, paused_badge, toggle_monitor_form};
use super::_probes::ProbeType;
use crate::discovered_slabs::_layout::{
    load_brand, resolve_theme, shell_themed, status_badge, ShellNav,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/monitors", handle)
        .name("monitors.list")
        .summary("List and add monitored websites and endpoints")
}

#[derive(Debug, sqlx::FromRow)]
struct MonitorRow {
    id: String,
    name: String,
    url: String,
    probe_type: String,
    method: String,
    expected_status: i64,
    status: String,
    last_status_code: Option<i64>,
    last_latency_ms: Option<i64>,
    enabled: i64,
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand(&ctx).await;

    let monitors: Vec<MonitorRow> = sqlx::query_as(
        "SELECT id, name, url, probe_type, method, expected_status, status, \
                last_status_code, last_latency_ms, enabled \
         FROM monitors \
         ORDER BY position ASC, id ASC",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let body = maud! {
        div class="space-y-7" {
            header class="space-y-1" {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Monitors" }
                p class="text-sm text-muted-foreground" {
                    "Add any URL to check every 60 seconds. Failed checks retry once before opening an outage."
                }
            }

            section class="card" {
                section class="space-y-4" {
                    form
                        id="quick-add-monitor-form"
                        method="post"
                        action=(crate::routes::monitors::create_monitor())
                        class="space-y-4"
                    {
                        div class="flex flex-col sm:flex-row gap-2.5" {
                            label for="quick-monitor-url" class="sr-only" { "Website URL" }
                            input
                                id="quick-monitor-url"
                                name="url"
                                type="text"
                                autocomplete="off"
                                spellcheck="false"
                                required
                                placeholder="https://example.com"
                                class="input flex-1 min-w-0";
                            button type="submit" class="btn-primary sm:w-auto" { "Start monitoring" }
                        }

                        details class="text-sm" {
                            summary class="cursor-pointer text-xs font-medium text-muted-foreground hover:text-foreground select-none" {
                                "More options: probe type, name, HTTP method, status code, and header"
                            }
                            div class="grid grid-cols-1 sm:grid-cols-2 gap-4 pt-4" {
                                div class="space-y-1.5" {
                                    label for="monitor-probe-type" class="label" { "Probe type" }
                                    select id="monitor-probe-type" name="probe_type" class="select w-full" {
                                        option value="http" selected { "HTTP website or API" }
                                        option value="smtp" { "SMTP mail server" }
                                        option value="mcp" { "MCP server discovery" }
                                    }
                                }
                                div class="space-y-1.5" {
                                    label for="monitor-name" class="label" { "Name" }
                                    input id="monitor-name" name="name" type="text" autocomplete="off" placeholder="Inferred from URL" class="input w-full";
                                }
                                div class="space-y-1.5" {
                                    label for="monitor-method" class="label" { "Method" }
                                    select id="monitor-method" name="method" class="select w-full" {
                                        option value="GET" selected { "GET" }
                                        option value="HEAD" { "HEAD" }
                                    }
                                }
                                div class="space-y-1.5" {
                                    label for="monitor-expected-status" class="label" { "Expected HTTP status" }
                                    input id="monitor-expected-status" name="expected_status" type="number" inputmode="numeric" min="100" max="599" placeholder="Any 2xx" class="input w-full";
                                }
                                div class="space-y-1.5" {
                                    label for="monitor-auth-header" class="label" { "Authorization header" }
                                    input id="monitor-auth-header" name="auth_header" type="password" autocomplete="new-password" spellcheck="false" placeholder="Bearer ..." class="input w-full";
                                }
                            }
                        }
                    }
                }
            }

            @if monitors.is_empty() {
                div class="bc-panel px-6 py-10 text-center space-y-1 text-sm text-muted-foreground" {
                    p class="font-medium text-foreground" { "No monitors yet" }
                    p { "Paste a URL above to start checking it every 60 seconds." }
                }
            } @else {
                div class="bc-panel bc-service-list" {
                    @for m in &monitors {
                        @let delete_url = crate::routes::monitors::delete_monitor(&m.id);
                        @let delete_headers = htmx::action_token_headers(&ctx.auth, &session.id, &Method::DELETE, &delete_url);
                        article id=(format!("monitor-row-{}", m.id)) class="bc-service-row flex flex-col sm:flex-row sm:items-center justify-between gap-3 sm:gap-4" {
                            div class="min-w-0 flex-1 space-y-1" {
                                div class="flex flex-wrap items-center gap-2" {
                                    (status_badge(&m.status))
                                    a href=(crate::routes::monitors::show_monitor(&m.id)) class="font-semibold text-foreground hover:underline truncate" {
                                        (m.name)
                                    }
                                    @let probe_kind = ProbeType::parse(&m.probe_type);
                                    @if probe_kind != ProbeType::Http {
                                        span class="badge-outline font-mono" { (probe_kind.badge_label()) }
                                    }
                                    (paused_badge(&m.id, m.enabled, false))
                                }
                                div class="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground font-mono" {
                                    span class="truncate max-w-full sm:max-w-md" { (m.url) }
                                    span class="bc-inline-meta-sep" aria-hidden="true" { "·" }
                                    @if ProbeType::parse(&m.probe_type) == ProbeType::Smtp {
                                        span { "SMTP EHLO" }
                                    } @else if ProbeType::parse(&m.probe_type) == ProbeType::Mcp {
                                        span { "MCP OAuth" }
                                    } @else {
                                        span { (m.method) " " (format_expected_status(m.expected_status)) }
                                    }
                                    @if let Some(code) = m.last_status_code {
                                        span class="bc-inline-meta-sep" aria-hidden="true" { "·" }
                                        span { "HTTP " (code) }
                                    }
                                    @if let Some(ms) = m.last_latency_ms {
                                        span class="bc-inline-meta-sep" aria-hidden="true" { "·" }
                                        span { (ms) " ms" }
                                    }
                                }
                            }
                            div class="flex flex-wrap items-center gap-2 shrink-0 pt-0.5 sm:pt-0" {
                                a href=(crate::routes::monitors::show_monitor(&m.id)) class="btn-outline btn-sm" {
                                    "Details"
                                }
                                (toggle_monitor_form(&m.id, m.enabled, Some("list")))
                                button
                                    type="button"
                                    class="btn-outline btn-sm text-destructive"
                                    hx-delete=(delete_url)
                                    hx-headers=(delete_headers)
                                    hx-confirm=(format!("Delete {} and all its check history?", m.name))
                                    hx-swap="none"
                                {
                                    "Delete"
                                }
                            }
                        }
                    }
                }
            }
        }
    };

    let page = shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(Some(&session), crate::routes::monitors::list_monitors()),
        theme,
        "Monitors",
        flash.as_ref(),
        body,
    );
    Ok((jar, page))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn lists_monitors_and_shows_single_url_add_form() {
        let app = crate::test_app().await;
        app.get("/monitors").await.assert_unauthorized();

        let cookie = app.acting_as("usr_1", "member").await;
        app.get_with_cookie("/monitors", &cookie)
            .await
            .assert_ok()
            .assert_contains("Start monitoring")
            .assert_contains("quick-monitor-url");
    }
}
