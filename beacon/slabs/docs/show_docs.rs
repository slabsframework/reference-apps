use axum::extract::State;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{
    load_current_organization, MAX_MONITORS, MAX_PERSONAL_ACCESS_TOKENS,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/docs", handle)
        .name("docs.show_docs")
        .summary("API and webhook documentation for signed-in operators")
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    let can_administer = org.can_administer();
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = crate::discovered_slabs::_layout::resolve_theme(&ctx, &jar);
    let brand = crate::discovered_slabs::_layout::load_brand_for_org(&ctx, &org).await;

    let body = render_body(can_administer, ctx.config.webhook_disable_after_failures);
    let page = crate::discovered_slabs::_layout::shell_themed(
        &ctx,
        &brand,
        &crate::discovered_slabs::_layout::ShellNav::new(
            Some(&session),
            Some(&org),
            crate::routes::docs::show_docs(),
        ),
        theme,
        "Docs",
        flash.as_ref(),
        body,
    );
    Ok((jar, page))
}

fn render_body(can_administer: bool, webhook_disable_after_failures: u32) -> Markup {
    let curl_list_monitors = "\
curl -H \"Authorization: Bearer slb_your_token\" \\
     -H \"Accept: application/json\" \\
     https://beaconprobes.com/monitors";

    let curl_create_monitor = "\
curl -X POST https://beaconprobes.com/monitors \\
     -H \"Authorization: Bearer slb_your_write_token\" \\
     -H \"Accept: application/json\" \\
     -d \"name=Core+API&url=https://api.example.com/health&method=GET&expected_status=200\"";

    let webhook_envelope = "\
{
  \"action\": \"incident.escalated\",
  \"scope_id\": \"org_01...\",
  \"occurred_at\": \"2026-12-07T16:00:00Z\",
  \"data\": {
    \"incident_id\": \"inc_01...\",
    \"title\": \"Core API is down\",
    \"status\": \"investigating\"
  }
}";

    let heartbeat_example = "\
TS=$(date +%s)
BODY='{\"job\":\"nightly-backup\"}'
SIG=\"sha256=$(printf '%s.%s' \"$TS\" \"$BODY\" | openssl dgst -sha256 -hmac \"$HEARTBEAT_SECRET\" -r | awk '{print $1}')\"

curl -X POST https://beaconprobes.com/webhooks/heartbeat/mon_01... \\
     -H \"X-Beacon-Timestamp: $TS\" \\
     -H \"X-Beacon-Delivery: run-$TS\" \\
     -H \"X-Beacon-Signature: $SIG\" \\
     -H \"Content-Type: application/json\" \\
     -d \"$BODY\"";

    maud! {
        section class="space-y-7" {
            header class="space-y-3" {
                div class="space-y-1" {
                    h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Docs" }
                    p class="text-sm text-muted-foreground" {
                        "Reference for personal access tokens, HTTP API endpoints, outgoing webhooks, and inbound heartbeats."
                    }
                }
                nav aria-label="Documentation sections" class="flex flex-wrap items-center gap-2 text-xs" {
                    a href="#authentication" class="btn-outline btn-sm" { "Authentication" }
                    a href="#api-endpoints" class="btn-outline btn-sm" { "API endpoints" }
                    a href="#outgoing-webhooks" class="btn-outline btn-sm" { "Outgoing webhooks" }
                    a href="#inbound-heartbeats" class="btn-outline btn-sm" { "Inbound heartbeats" }
                    a href=(crate::routes::settings::show_settings()) class="btn-outline btn-sm" { "Open account" }
                }
            }

            article id="authentication" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Authentication" }
                    p {
                        "Create up to " (MAX_PERSONAL_ACCESS_TOKENS) " personal access tokens across all your organizations in "
                        a href=(crate::routes::settings::show_settings()) class="underline underline-offset-4 hover:text-foreground" { "Account" }
                        ". Each token can only access the organization you were signed in to when you created it. Tokens start with "
                        code class="font-mono text-xs" { "slb_" }
                        " and appear once when you create them."
                    }
                }
                section class="space-y-4 text-sm" {
                    p class="text-muted-foreground" {
                        "Pass your token in the "
                        code class="font-mono text-xs text-foreground" { "Authorization" }
                        " header and send "
                        code class="font-mono text-xs text-foreground" { "Accept: application/json" }
                        " on routes that also render HTML."
                    }
                    div class="overflow-x-auto" {
                        table class="table w-full text-sm" {
                            thead {
                                tr {
                                    th { "Permission" }
                                    th { "Allowed operations" }
                                }
                            }
                            tbody {
                                tr {
                                    td { span class="status-pill pill-up" { "read" } }
                                    td class="text-muted-foreground" { "List monitors in the token's organization." }
                                }
                                tr {
                                    td { span class="status-pill pill-pending" { "write" } }
                                    td class="text-muted-foreground" {
                                        "Read endpoints plus declaring incidents, pausing or resuming monitors, and creating monitors when you are an admin of the token's organization."
                                    }
                                }
                            }
                        }
                    }
                    div class="space-y-2" {
                        p class="text-xs font-medium text-muted-foreground" { "List monitors" }
                        pre class="rounded-md bg-background border border-border p-3 text-xs font-mono overflow-x-auto" {
                            code { (curl_list_monitors) }
                        }
                    }
                    @if can_administer {
                        div class="space-y-2" {
                            p class="text-xs font-medium text-muted-foreground" { "Create a monitor, for organization admins, up to " (MAX_MONITORS) " per organization" }
                            pre class="rounded-md bg-background border border-border p-3 text-xs font-mono overflow-x-auto" {
                                code { (curl_create_monitor) }
                            }
                        }
                    }
                }
            }

            article id="api-endpoints" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "API endpoints" }
                    p { "Authenticated Bearer routes and public JSON endpoints." }
                }
                section class="space-y-4" {
                    div class="overflow-x-auto" {
                        table class="table w-full text-sm" {
                            thead {
                                tr {
                                    th { "Method" }
                                    th { "Path" }
                                    th { "Auth" }
                                    th { "Details" }
                                }
                            }
                            tbody {
                                tr {
                                    td { code class="font-mono text-xs" { "GET" } }
                                    td { code class="font-mono text-xs break-all" { (crate::routes::monitors::list_monitors()) } }
                                    td class="text-xs text-muted-foreground" { "Bearer read or write" }
                                    td class="text-xs text-muted-foreground" {
                                        "Cursor-paginated monitors. Supports "
                                        code class="font-mono" { "enabled" }
                                        ", "
                                        code class="font-mono" { "cursor" }
                                        ", and "
                                        code class="font-mono" { "limit" }
                                        " up to 100."
                                    }
                                }
                                tr {
                                    td { code class="font-mono text-xs" { "POST" } }
                                    td { code class="font-mono text-xs break-all" { (crate::routes::monitors::create_monitor()) } }
                                    td class="text-xs text-muted-foreground" { "Bearer write, organization admin" }
                                    td class="text-xs text-muted-foreground" {
                                        "Form-encoded fields: "
                                        code class="font-mono" { "name" }
                                        ", "
                                        code class="font-mono" { "url" }
                                        ", optional "
                                        code class="font-mono" { "method" }
                                        " using "
                                        code class="font-mono" { "GET" }
                                        " or "
                                        code class="font-mono" { "HEAD" }
                                        ", "
                                        code class="font-mono" { "expected_status" }
                                        ", and "
                                        code class="font-mono" { "auth_header" }
                                        ". Returns the one-time "
                                        code class="font-mono" { "heartbeat_secret" }
                                        ". Beacon Probes checks enabled monitors every 60 seconds."
                                    }
                                }
                                tr {
                                    td { code class="font-mono text-xs" { "POST" } }
                                    td { code class="font-mono text-xs break-all" { "/monitors/{monitor_id}/toggle" } }
                                    td class="text-xs text-muted-foreground" { "Bearer write" }
                                    td class="text-xs text-muted-foreground" { "Pause or resume checks for a monitor in your organization." }
                                }
                                tr {
                                    td { code class="font-mono text-xs" { "POST" } }
                                    td { code class="font-mono text-xs break-all" { (crate::routes::incidents::create_incident()) } }
                                    td class="text-xs text-muted-foreground" { "Bearer write" }
                                    td class="text-xs text-muted-foreground" {
                                        "Form-encoded fields: "
                                        code class="font-mono" { "title" }
                                        ", "
                                        code class="font-mono" { "severity" }
                                        " set to "
                                        code class="font-mono" { "minor" }
                                        ", "
                                        code class="font-mono" { "major" }
                                        ", or "
                                        code class="font-mono" { "critical" }
                                        ", "
                                        code class="font-mono" { "body_md" }
                                        ", and optional "
                                        code class="font-mono" { "monitor_id" }
                                        "."
                                    }
                                }
                                tr {
                                    td { code class="font-mono text-xs" { "GET" } }
                                    td { code class="font-mono text-xs break-all" { (crate::routes::status::show_status()) } }
                                    td class="text-xs text-muted-foreground" { "Public" }
                                    td class="text-xs text-muted-foreground" {
                                        "Send "
                                        code class="font-mono" { "Accept: application/json" }
                                        " for the live status snapshot and monitor checks."
                                    }
                                }
                                tr {
                                    td { code class="font-mono text-xs" { "GET" } }
                                    td { code class="font-mono text-xs break-all" { (crate::routes::incidents::list_incidents()) } }
                                    td class="text-xs text-muted-foreground" { "Public" }
                                    td class="text-xs text-muted-foreground" {
                                        "Send "
                                        code class="font-mono" { "Accept: application/json" }
                                        " for paginated incidents. Supports "
                                        code class="font-mono" { "status=ongoing" }
                                        ", "
                                        code class="font-mono" { "q" }
                                        ", "
                                        code class="font-mono" { "cursor" }
                                        ", and "
                                        code class="font-mono" { "limit" }
                                        "."
                                    }
                                }
                                tr {
                                    td { code class="font-mono text-xs" { "GET" } }
                                    td { code class="font-mono text-xs break-all" { "/health/ready" } }
                                    td class="text-xs text-muted-foreground" { "Public" }
                                    td class="text-xs text-muted-foreground" { "Readiness probe returning HTTP 200 and JSON status." }
                                }
                            }
                        }
                    }
                    p class="text-xs text-muted-foreground" {
                        "Create tokens from Account via "
                        code class="font-mono" { "POST " (crate::routes::auth::create_api_token()) }
                        ", and register webhooks from Organization via "
                        code class="font-mono" { "POST " (crate::routes::webhooks::register_webhook()) }
                        "."
                    }
                }
            }

            article id="outgoing-webhooks" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Outgoing webhooks" }
                    p {
                        "Organization admins can register HTTPS webhook callbacks in "
                        a href=(crate::routes::organizations::show_organization()) class="underline underline-offset-4 hover:text-foreground" { "Organization" }
                        ". Beacon Probes rejects private network addresses."
                    }
                }
                section class="space-y-4 text-sm" {
                    div class="space-y-2" {
                        h3 class="text-sm font-semibold text-foreground" { "Delivery headers" }
                        div class="overflow-x-auto" {
                            table class="table w-full text-sm" {
                                thead {
                                    tr {
                                        th { "Header" }
                                        th { "Value" }
                                    }
                                }
                                tbody {
                                    tr {
                                        td { code class="font-mono text-xs" { "X-Slabs-Event" } }
                                        td class="text-xs text-muted-foreground" { "Event name, such as incident.created." }
                                    }
                                    tr {
                                        td { code class="font-mono text-xs" { "X-Slabs-Delivery" } }
                                        td class="text-xs text-muted-foreground" { "Unique delivery identifier for deduplication." }
                                    }
                                    tr {
                                        td { code class="font-mono text-xs" { "X-Slabs-Signature" } }
                                        td class="text-xs text-muted-foreground" {
                                            "HMAC-SHA256 hex digest of the raw request body using your "
                                            code class="font-mono" { "whsec_" }
                                            " secret, prefixed with "
                                            code class="font-mono" { "sha256=" }
                                            "."
                                        }
                                    }
                                }
                            }
                        }
                    }

                    div class="space-y-2" {
                        h3 class="text-sm font-semibold text-foreground" { "Subscribed events" }
                        div class="overflow-x-auto" {
                            table class="table w-full text-sm" {
                                thead {
                                    tr {
                                        th { "Event" }
                                        th { "When it fires" }
                                    }
                                }
                                tbody {
                                    tr {
                                        td { code class="font-mono text-xs" { "incident.created" } }
                                        td class="text-xs text-muted-foreground" {
                                            "Fires when an operator declares an incident or when a monitor records two consecutive failed checks."
                                        }
                                    }
                                    tr {
                                        td { code class="font-mono text-xs" { "incident.updated" } }
                                        td class="text-xs text-muted-foreground" {
                                            "Fires when an operator saves a non-resolved incident update."
                                        }
                                    }
                                    tr {
                                        td { code class="font-mono text-xs" { "incident.resolved" } }
                                        td class="text-xs text-muted-foreground" {
                                            "Fires when an operator resolves an incident or when a failing monitor recovers."
                                        }
                                    }
                                    tr {
                                        td { code class="font-mono text-xs" { "incident.escalated" } }
                                        td class="text-xs text-muted-foreground" {
                                            "Fires 15 minutes after incident creation if nobody acknowledges or resolves the incident."
                                        }
                                    }
                                }
                            }
                        }
                    }

                    div class="space-y-2" {
                        p class="text-xs font-medium text-muted-foreground" { "Payload envelope" }
                        pre class="rounded-md bg-background border border-border p-3 text-xs font-mono overflow-x-auto" {
                            code { (webhook_envelope) }
                        }
                    }

                    div class="space-y-2" {
                        h3 class="text-sm font-semibold text-foreground" { "Failed deliveries" }
                        p class="text-muted-foreground" {
                            "Your endpoint must answer with a 2xx status. Beacon Probes makes up to 5 attempts per delivery."
                        }
                        @if webhook_disable_after_failures > 0 {
                            p class="text-muted-foreground" {
                                "After " (webhook_disable_after_failures) " failed attempts in a row, Beacon Probes stops sending to that webhook. "
                                "An organization admin can turn it back on in "
                                a href=(crate::routes::organizations::show_organization()) class="underline underline-offset-4 hover:text-foreground" { "Organization" }
                                "."
                            }
                        }
                    }
                }
            }

            article id="inbound-heartbeats" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Inbound heartbeats" }
                    p {
                        "Background jobs can push check-ins to "
                        code class="font-mono text-xs break-all" { "POST /webhooks/heartbeat/{monitor_id}" }
                        " using the monitor's one-time "
                        code class="font-mono text-xs" { "heartbeat_secret" }
                        "."
                    }
                }
                section class="space-y-4 text-sm" {
                    div class="overflow-x-auto" {
                        table class="table w-full text-sm" {
                            thead {
                                tr {
                                    th { "Header" }
                                    th { "Requirement" }
                                }
                            }
                            tbody {
                                tr {
                                    td { code class="font-mono text-xs" { "X-Beacon-Timestamp" } }
                                    td class="text-xs text-muted-foreground" { "Unix epoch seconds within 300 seconds of server time." }
                                }
                                tr {
                                    td { code class="font-mono text-xs" { "X-Beacon-Delivery" } }
                                    td class="text-xs text-muted-foreground" { "Unique idempotency key up to 200 bytes. Replays return accepted: false." }
                                }
                                tr {
                                    td { code class="font-mono text-xs" { "X-Beacon-Signature" } }
                                    td class="text-xs text-muted-foreground" {
                                        code class="font-mono" { "sha256=" }
                                        " followed by the HMAC-SHA256 hex digest of "
                                        code class="font-mono" { "<timestamp>.<raw_body>" }
                                        "."
                                    }
                                }
                            }
                        }
                    }
                    div class="space-y-2" {
                        p class="text-xs font-medium text-muted-foreground" { "Send a signed heartbeat" }
                        pre class="rounded-md bg-background border border-border p-3 text-xs font-mono overflow-x-auto" {
                            code { (heartbeat_example) }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn docs_requires_authentication_and_renders_api_and_webhook_reference() {
        let app = crate::test_app().await;

        app.get("/docs").await.assert_unauthorized();

        let member_cookie = app.acting_as("usr_member", "member").await;
        let member_res = app.get_with_cookie("/docs", &member_cookie).await;
        member_res
            .assert_ok()
            .assert_contains("<title>Docs · Beacon Probes</title>")
            .assert_contains(">Docs</h1>")
            .assert_contains("personal access tokens across all your organizations")
            .assert_contains("Each token can only access the organization you were signed in to")
            .assert_contains("X-Slabs-Signature")
            .assert_contains("incident.created")
            .assert_contains("incident.updated")
            .assert_contains("incident.resolved")
            .assert_contains("incident.escalated")
            .assert_contains("/webhooks/heartbeat/{monitor_id}")
            .assert_contains("X-Beacon-Signature");
        assert!(!member_res.text().contains("Create a monitor"));

        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        let admin_res = app.get_with_cookie("/docs", &admin_cookie).await;
        admin_res
            .assert_ok()
            .assert_contains("Create a monitor")
            .assert_contains("incident.escalated");
    }
}
