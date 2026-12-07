use axum::{
    body::Bytes,
    extract::{Multipart, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    load_brand_for_viewer, resolve_theme, shell_themed, ShellNav,
};
use crate::discovered_slabs::_limits::max_bug_storage_bytes;
use crate::discovered_slabs::_organizations::{load_optional_organization, CurrentOrganization};

use super::_helpers::{
    format_byte_size, resolve_attachment_content_type, sanitize_line, sanitize_multiline,
    sanitize_referer_path, sanitize_source_file, verify_attachment_magic_bytes,
};

const MIN_DESCRIPTION_CHARS: usize = 3;
const MAX_DESCRIPTION_CHARS: usize = 4_000;
const MAX_TITLE_CHARS: usize = 200;
const MAX_ATTACHMENTS: usize = 3;
const MAX_ATTACHMENT_BYTES: usize = 5 * 1024 * 1024;
const MAX_TOTAL_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
const RATE_LIMIT_MAX_REPORTS: u32 = 5;
const RATE_LIMIT_WINDOW_SECS: u64 = 900;
const MAX_BUG_REPORTS_PER_DAY_GLOBAL: u64 = 100;

pub fn slab() -> SlabDef {
    SlabDef::post("/support/report_bug", handle)
        .name("support.report_bug")
        .summary("Submit a user bug report with optional attachments")
        .max_body_bytes(11 * 1024 * 1024)
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub status: String,
    pub attachments: usize,
}

#[derive(Debug, Serialize)]
struct StoredAttachment {
    blob_id: String,
    filename: String,
    content_type: String,
    byte_size: i64,
}

struct PendingAttachment {
    filename: String,
    content_type: &'static str,
    bytes: Bytes,
}

/// Build the incident detail shown in `SLABS_INCIDENT_NOTIFY_EMAIL` alerts and
/// `slabs incidents show`. Reporter context comes first because alert emails
/// show only the first 600 characters of the detail.
fn bug_report_detail(
    user_id: &str,
    account_role: &str,
    reporter: Option<&(String, String)>,
    org: Option<&CurrentOrganization>,
    page: Option<&str>,
    attachments: &[StoredAttachment],
    description: &str,
) -> String {
    let mut lines = Vec::new();
    match reporter {
        Some((name, email)) => lines.push(format!(
            "Reporter: {} ({}, {user_id})",
            sanitize_line(name),
            sanitize_line(email)
        )),
        None => lines.push(format!("Reporter user ID: {user_id}")),
    }
    lines.push(format!("Account role: {}", sanitize_line(account_role)));
    if let Some(org) = org {
        lines.push(format!(
            "Organization: {} ({}, role: {})",
            sanitize_line(&org.name),
            org.id,
            sanitize_line(&org.role)
        ));
    }
    if let Some(path) = page {
        lines.push(format!("Page: {}", sanitize_line(path)));
    }
    if attachments.is_empty() {
        lines.push("Attachments: None".to_string());
    } else {
        lines.push(format!("Attachments ({}):", attachments.len()));
        for att in attachments {
            lines.push(format!(
                "- {} ({}, {}, blob {})",
                sanitize_line(&att.filename),
                sanitize_line(&att.content_type),
                format_byte_size(att.byte_size),
                att.blob_id
            ));
        }
    }
    lines.push(String::new());
    lines.push(sanitize_multiline(description));
    lines.join("\n")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    ClientIp(ip): ClientIp,
    mut multipart: Multipart,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit.check_pair(
        &format!("bug_report:ip:{ip}"),
        RATE_LIMIT_MAX_REPORTS,
        &format!("bug_report:user:{}", session.user_id),
        RATE_LIMIT_MAX_REPORTS,
        RATE_LIMIT_WINDOW_SECS,
    )?;
    ctx.rate_limit
        .check_in("bug_report_day", &session.user_id, 20, 86_400)?;

    let mut title: Option<String> = None;
    let mut description = String::new();
    let mut source_file: Option<String> = None;
    let mut pending_attachments: Vec<PendingAttachment> = Vec::new();
    let mut total_attachment_bytes: usize = 0;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| SlabError::bad_request(format!("invalid multipart payload: {e}")))?
    {
        let field_name = field.name().unwrap_or("").to_string();
        match field_name.as_str() {
            "title" => {
                let val = field
                    .text()
                    .await
                    .map_err(|e| SlabError::bad_request(format!("invalid title field: {e}")))?;
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    title = Some(trimmed.to_string());
                }
            }
            "description" => {
                let val = field.text().await.map_err(|e| {
                    SlabError::bad_request(format!("invalid description field: {e}"))
                })?;
                description = val.trim().to_string();
            }
            "source_file" => {
                let val = field.text().await.map_err(|e| {
                    SlabError::bad_request(format!("invalid source_file field: {e}"))
                })?;
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    source_file = Some(trimmed.to_string());
                }
            }
            "attachments" | "attachment" => {
                let raw_filename = field.file_name().unwrap_or("").to_string();
                let raw_ct = field.content_type().map(ToOwned::to_owned);
                let bytes = field.bytes().await.map_err(|e| {
                    SlabError::bad_request(format!("failed to read attachment: {e}"))
                })?;
                if bytes.is_empty() && raw_filename.is_empty() {
                    continue;
                }
                if pending_attachments.len() >= MAX_ATTACHMENTS {
                    return Err(SlabError::bad_request("Attach at most 3 files."));
                }
                if bytes.len() > MAX_ATTACHMENT_BYTES {
                    return Err(SlabError::bad_request(
                        "Each attachment must be 5 MiB or smaller.",
                    ));
                }
                total_attachment_bytes = total_attachment_bytes
                    .checked_add(bytes.len())
                    .ok_or_else(|| SlabError::bad_request("Attachment size overflow."))?;
                if total_attachment_bytes > MAX_TOTAL_ATTACHMENT_BYTES {
                    return Err(SlabError::bad_request(
                        "Total attachments must be 10 MiB or smaller.",
                    ));
                }
                let filename = if raw_filename.is_empty() {
                    "attachment.bin".to_string()
                } else {
                    raw_filename
                };
                let content_type = resolve_attachment_content_type(raw_ct.as_deref(), &filename)?;
                verify_attachment_magic_bytes(content_type, &bytes)?;
                pending_attachments.push(PendingAttachment {
                    filename,
                    content_type,
                    bytes,
                });
            }
            _ => {}
        }
    }

    let mut v = Validate::new();
    v.required("description", &description)
        .min_len("description", &description, MIN_DESCRIPTION_CHARS)
        .max_len("description", &description, MAX_DESCRIPTION_CHARS);
    if let Some(ref t) = title {
        v.max_len("title", t, MAX_TITLE_CHARS);
    }
    v.finish()?;

    // Each report emails the operators through Slabs incident alerts, which share the global
    // mail quota with subscriber alerts and sign-in codes. Cap valid reports across the instance
    // so a pool of fresh accounts cannot spend that quota.
    ctx.rate_limit.check_in(
        "bug_report_instance_day",
        "all",
        MAX_BUG_REPORTS_PER_DAY_GLOBAL,
        86_400,
    )?;

    if !pending_attachments.is_empty() {
        let used_bytes = ctx.storage.scope_usage_bytes("bug_report").await?;
        let pending_i64 = i64::try_from(total_attachment_bytes).unwrap_or(i64::MAX);
        if used_bytes.saturating_add(pending_i64) > max_bug_storage_bytes() {
            return Err(SlabError::too_many_requests(
                3_600,
                "Bug report attachment storage is full right now. Submit the report without attachments or try again later.",
            ));
        }
    }

    let mut stored_attachments: Vec<StoredAttachment> =
        Vec::with_capacity(pending_attachments.len());
    for att in pending_attachments {
        let meta = match ctx
            .storage
            .put_scoped(
                "bug_report",
                &att.filename,
                Some(att.content_type),
                &att.bytes,
            )
            .await
        {
            Ok(meta) => meta,
            Err(err) => {
                for saved in &stored_attachments {
                    if let Err(cleanup_err) = ctx.storage.delete(&saved.blob_id).await {
                        tracing::warn!(
                            error = %cleanup_err,
                            blob_id = %saved.blob_id,
                            "failed to clean up bug report attachment after upload failure"
                        );
                    }
                }
                return Err(err);
            }
        };
        stored_attachments.push(StoredAttachment {
            blob_id: meta.id,
            filename: meta.filename,
            content_type: meta.content_type,
            byte_size: meta.byte_size,
        });
    }

    let referer_path = sanitize_referer_path(&headers);
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|h| h.to_str().ok())
        .map(|s| {
            s.trim()
                .chars()
                .filter(|&c| !c.is_control())
                .take(256)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty());

    let resolved_source_file = sanitize_source_file(source_file.as_deref());
    let summary = title
        .clone()
        .unwrap_or_else(|| description.chars().take(120).collect());

    let reporter: Option<(String, String)> =
        sqlx::query_as("SELECT name, email FROM users WHERE id = ?")
            .bind(&session.user_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    let current_org = load_optional_organization(&ctx, &jar, Some(&session)).await;
    let detail = bug_report_detail(
        &session.user_id,
        &session.role,
        reporter.as_ref(),
        current_org.as_ref(),
        referer_path.as_deref(),
        &stored_attachments,
        &description,
    );

    // Recording the incident sends the alert email: Slabs emails
    // SLABS_INCIDENT_NOTIFY_EMAIL (or BEACON_SIGNUP_NOTIFY_EMAIL through
    // `with_incident_notify_fallback`) when an incident opens.
    let (record, _) = match ctx
        .incidents
        .record(IncidentInput {
            kind: "user_bug_report".to_string(),
            source_file: resolved_source_file,
            route_pattern: referer_path.clone(),
            status_code: None,
            error_message: sanitize_line(&summary),
            detail: Some(detail),
            context_json: json!({
                "title": title,
                "reporter_user_id": session.user_id,
                "reporter_role": session.role,
                "organization_id": current_org.as_ref().map(|org| org.id.as_str()),
                "referer_path": referer_path,
                "user_agent": user_agent,
                "git_sha": ctx.config.git_sha,
                "app_env": ctx.config.env.as_str(),
                "attachments": stored_attachments,
            }),
            git_sha: ctx.config.git_sha.clone(),
            custom_fingerprint: None,
        })
        .await
    {
        Ok(recorded) => recorded,
        Err(err) => {
            for saved in &stored_attachments {
                if let Err(cleanup_err) = ctx.storage.delete(&saved.blob_id).await {
                    tracing::warn!(
                        error = %cleanup_err,
                        blob_id = %saved.blob_id,
                        "failed to clean up bug report attachment after incident write failure"
                    );
                }
            }
            return Err(err);
        }
    };

    tracing::info!(
        incident_id = %record.id,
        user_id = %session.user_id,
        attachments = stored_attachments.len(),
        "recorded user bug report"
    );

    if htmx::wants_json(&headers) {
        return Ok((
            StatusCode::CREATED,
            Json(Output {
                id: record.id,
                status: record.status,
                attachments: stored_attachments.len(),
            }),
        )
            .into_response());
    }

    let return_href = referer_path.as_deref().unwrap_or("/");
    let confirmation = maud! {
        section class="card max-w-xl mx-auto" {
            header {
                h1 class="text-xl sm:text-2xl font-semibold tracking-[-0.025em]" { "Bug report submitted" }
                p { "Your report and diagnostics were recorded in the Beacon Probes incident inbox." }
            }
            section class="space-y-4 text-sm" {
                p class="text-muted-foreground" {
                    "Reference ID: "
                    code class="rounded bg-muted px-2 py-0.5 text-xs font-mono text-foreground" translate="no" { (record.id) }
                }
                div {
                    a href=(return_href) class="btn-outline btn-sm" { "Back" }
                }
            }
        }
    };

    if htmx::is_htmx(&headers) {
        return Ok((StatusCode::CREATED, confirmation).into_response());
    }

    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand_for_viewer(&ctx, current_org.as_ref()).await;
    Ok((
        StatusCode::CREATED,
        shell_themed(
            &ctx,
            &brand,
            &ShellNav::new(Some(&session), current_org.as_ref(), return_href),
            theme,
            "Bug report submitted",
            None,
            confirmation,
        ),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use slabs::prelude::SESSION_COOKIE_NAME;

    #[tokio::test]
    async fn requires_authentication() {
        let app = crate::test_app().await;
        let req = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=BOUND")
            .body(Body::from("--BOUND--\r\n"))
            .unwrap();
        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn records_bug_report_with_attachment() {
        let app = crate::test_app().await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_reporter", "member", 1)
            .await
            .unwrap();

        let boundary = "SLABSBUGBOUNDARY";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nBroken button\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nClicking save does nothing on mobile.\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"source_file\"\r\n\r\nslabs/pages/show_home.rs\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"attachments\"; filename=\"shot.png\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(b"\x89PNG\r\n\x1a\nfake-png-bytes");
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let req = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(
                header::COOKIE,
                format!("{SESSION_COOKIE_NAME}={}", cookie.value()),
            )
            .header(header::ACCEPT, "application/json")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header(
                header::REFERER,
                "https://app.example.com/settings/profile?token=secret",
            )
            .header(header::USER_AGENT, "SlabsTest/1.0")
            .body(Body::from(body))
            .unwrap();

        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::CREATED);

        let payload: serde_json::Value = serde_json::from_slice(&res.bytes).unwrap();
        let incident_id = payload["id"].as_str().unwrap();
        assert_eq!(payload["attachments"], 1);

        let inc = app.ctx.incidents.get(incident_id).await.unwrap().unwrap();
        assert_eq!(inc.kind, "user_bug_report");
        assert_eq!(inc.source_file, "slabs/pages/show_home.rs");
        assert_eq!(inc.route_pattern.as_deref(), Some("/settings/profile"));
        let detail = inc.detail.as_deref().unwrap();
        assert!(detail.starts_with("Reporter user ID: usr_reporter\nAccount role: member\n"));
        assert!(detail.contains("Page: /settings/profile"));
        assert!(detail.contains("Attachments (1):\n- shot.png (image/png, 22 B, blob blb_"));
        assert!(detail.ends_with("\n\nClicking save does nothing on mobile."));

        let ctx_val: serde_json::Value = serde_json::from_str(&inc.context_json).unwrap();
        assert_eq!(ctx_val["reporter_user_id"], "usr_reporter");
        assert_eq!(ctx_val["referer_path"], "/settings/profile");
        let blob_id = ctx_val["attachments"][0]["blob_id"].as_str().unwrap();

        assert!(app
            .ctx
            .storage
            .get_scoped(blob_id, Some("bug_report"))
            .await
            .unwrap()
            .is_some());
        assert!(app
            .ctx
            .storage
            .get_scoped(blob_id, None)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn browser_submission_renders_inside_themed_beacon_shell() {
        let app = crate::test_app().await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_reporter2", "member", 1)
            .await
            .unwrap();
        let theme_cookie = app
            .ctx
            .auth
            .sign_cookie(
                slabs::THEME_COOKIE_NAME,
                "dark",
                std::time::Duration::from_secs(3600),
            )
            .unwrap()
            .to_string();
        let theme_pair = theme_cookie.split(';').next().unwrap();

        let boundary = "SLABSTHEMEDBUG";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nDark mode check.\r\n--{boundary}--\r\n"
        );
        let req = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(
                header::COOKIE,
                format!("{SESSION_COOKIE_NAME}={}; {theme_pair}", cookie.value()),
            )
            .header(header::ACCEPT, "text/html")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();

        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::CREATED);
        let html = res.text();
        assert!(html.contains("class=\"bc-header\""));
        assert!(html.contains("class=\"dark\""));
        assert!(html.contains("Bug report submitted"));
    }

    #[tokio::test]
    async fn floating_bug_widget_renders_only_for_signed_in_users() {
        let app = crate::test_app().await;

        let anon = app.get("/dashboard").await;
        anon.assert_ok();
        let anon_html = anon.text();
        assert!(!anon_html.contains("data-bug-widget"));
        assert!(!anon_html.contains("/support/report_bug"));

        let member_cookie = app.acting_as("usr_member", "member").await;
        let authed = app.get_with_cookie("/dashboard", &member_cookie).await;
        authed
            .assert_ok()
            .assert_contains("data-bug-widget")
            .assert_contains("data-bug-trigger")
            .assert_contains("data-bug-dialog")
            .assert_contains("data-bug-close")
            .assert_contains("data-bug-report-form")
            .assert_contains("/support/report_bug");
    }

    fn report_request(cookie_value: &str, boundary: &str, body: Vec<u8>) -> Request<Body> {
        Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(
                header::COOKIE,
                format!("{SESSION_COOKIE_NAME}={cookie_value}"),
            )
            .header(header::ACCEPT, "application/json")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header(
                header::REFERER,
                "https://beaconprobes.com/dashboard?tab=monitors",
            )
            .body(Body::from(body))
            .unwrap()
    }

    /// Slabs sends incident emails from a background task, so poll the outbox.
    async fn wait_for_email(app: &slabs::test::TestApp) {
        slabs::test::eventually(std::time::Duration::from_secs(2), || async {
            !app.sent_emails().await.is_empty()
        })
        .await;
    }

    #[tokio::test]
    async fn emails_incident_recipients_with_reporter_details() {
        let app =
            crate::test_app_with_config(|c| c.with_incident_notify_email("bugs@example.test"))
                .await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_member", "member", 1)
            .await
            .unwrap();

        let boundary = "SLABSBUGNOTIFY";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nDashboard chart freezes\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nExpected 24h latency chart to render.\nInstead the panel stayed blank.\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"source_file\"\r\n\r\nslabs/_layout.rs\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"attachments\"; filename=\"chart.png\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(b"\x89PNG\r\n\x1a\nfake-png-bytes");
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let res = app
            .request(report_request(cookie.value(), boundary, body))
            .await;
        assert_eq!(res.status, StatusCode::CREATED);
        let payload: serde_json::Value = serde_json::from_slice(&res.bytes).unwrap();
        let incident_id = payload["id"].as_str().unwrap();

        wait_for_email(&app).await;
        let email = app.last_sent_email().await.expect("bug report email");
        assert_eq!(email.to_addr, "bugs@example.test");
        assert!(email.subject.contains("incident.opened (user_bug_report)"));
        assert!(email.subject.ends_with("Dashboard chart freezes"));
        let text = &email.text_body;
        assert!(text.contains(&format!("Incident ID: {incident_id}")));
        assert!(text.contains("Source file: slabs/_layout.rs"));
        assert!(text.contains("Reporter: usr_member (usr_member@example.test, usr_member)"));
        assert!(text.contains("Account role: member"));
        assert!(text.contains("Organization: Beacon Probes (org_beacon, role: member)"));
        assert!(text.contains("Page: /dashboard"));
        assert!(text.contains("Attachments (1):"));
        assert!(text.contains("- chart.png (image/png, 22 B, blob blb_"));
        assert!(text.contains("Expected 24h latency chart to render."));
        assert!(text.contains("Instead the panel stayed blank."));
        assert!(text.contains(&format!("slabs incidents show {incident_id}")));
        assert!(email
            .html_body
            .as_deref()
            .is_some_and(|html| html.contains("Reporter: usr_member")));
    }

    #[tokio::test]
    async fn falls_back_to_signup_notify_email_when_slabs_incident_email_is_unset() {
        let app = crate::with_signup_notify_email(
            Some("owner@example.test"),
            crate::test_app_with_config(crate::with_incident_notify_fallback),
        )
        .await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_member", "member", 1)
            .await
            .unwrap();

        let boundary = "SLABSBUGFALLBACK";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nAlert email link returned 404.\r\n--{boundary}--\r\n"
        );
        let res = app
            .request(report_request(cookie.value(), boundary, body.into_bytes()))
            .await;
        assert_eq!(res.status, StatusCode::CREATED);

        wait_for_email(&app).await;
        let email = app.last_sent_email().await.expect("fallback email");
        assert_eq!(email.to_addr, "owner@example.test");
        assert!(email.subject.ends_with("Alert email link returned 404."));
        assert!(email.text_body.contains("Attachments: None"));
    }

    #[tokio::test]
    async fn skips_notification_when_no_notify_email_is_configured() {
        let app = crate::test_app().await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_member", "member", 1)
            .await
            .unwrap();

        let boundary = "SLABSBUGNONOTIFY";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nMinor alignment glitch.\r\n--{boundary}--\r\n"
        );
        let res = app
            .request(report_request(cookie.value(), boundary, body.into_bytes()))
            .await;
        assert_eq!(res.status, StatusCode::CREATED);
        assert_eq!(app.drain_jobs().await, 0);

        // With no recipients, Slabs skips the email before spawning any send.
        assert!(app.sent_emails().await.is_empty());
    }

    #[tokio::test]
    async fn stores_the_incident_summary_on_a_single_line() {
        let app = crate::test_app().await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_member", "member", 1)
            .await
            .unwrap();

        let boundary = "SLABSBUGSUMMARY";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nSave fails\r\nBcc: someone@example.test\tnow\r\n--{boundary}--\r\n"
        );
        let res = app
            .request(report_request(cookie.value(), boundary, body.into_bytes()))
            .await;
        assert_eq!(res.status, StatusCode::CREATED);
        let payload: serde_json::Value = serde_json::from_slice(&res.bytes).unwrap();
        let incident_id = payload["id"].as_str().unwrap();

        let inc = app.ctx.incidents.get(incident_id).await.unwrap().unwrap();
        assert!(!inc.error_message.chars().any(char::is_control));
        assert!(inc.error_message.starts_with("Save fails"));
        assert!(inc.error_message.ends_with("Bcc: someone@example.test now"));
    }

    fn build_multipart(boundary: &str, attachments: &[(&str, &str, &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nAttachment validation check.\r\n"
            )
            .as_bytes(),
        );
        for (filename, content_type, data) in attachments {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"attachments\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
                )
                .as_bytes(),
            );
            body.extend_from_slice(data);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        body
    }

    #[test]
    fn magic_bytes_validation_checks_all_supported_formats() {
        assert!(
            super::verify_attachment_magic_bytes("image/png", b"\x89PNG\r\n\x1a\nrest").is_ok()
        );
        assert!(
            super::verify_attachment_magic_bytes("image/jpeg", &[0xFF, 0xD8, 0xFF, 0xE0]).is_ok()
        );
        assert!(super::verify_attachment_magic_bytes("image/gif", b"GIF87a...").is_ok());
        assert!(super::verify_attachment_magic_bytes("image/gif", b"GIF89a...").is_ok());
        assert!(
            super::verify_attachment_magic_bytes("image/webp", b"RIFF\x24\x00\x00\x00WEBP").is_ok()
        );
        assert!(super::verify_attachment_magic_bytes("text/plain", b"hello\nworld").is_ok());

        assert!(super::verify_attachment_magic_bytes("image/png", b"<html>nope</html>").is_err());
        assert!(super::verify_attachment_magic_bytes("image/jpeg", b"not-jpeg").is_err());
        assert!(super::verify_attachment_magic_bytes("image/gif", b"GIF00a").is_err());
        assert!(
            super::verify_attachment_magic_bytes("image/webp", b"RIFF\x24\x00\x00\x00WAVE")
                .is_err()
        );
        assert!(super::verify_attachment_magic_bytes("text/plain", b"abc\0def").is_err());
        assert!(super::verify_attachment_magic_bytes("text/plain", &[0xFF, 0xFE]).is_err());
    }

    #[tokio::test]
    async fn rejects_video_and_spoofed_magic_bytes_and_accepts_valid_formats() {
        let app = crate::test_app().await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_magic", "member", 1)
            .await
            .unwrap();
        let cookie_header = format!("{SESSION_COOKIE_NAME}={}", cookie.value());

        // Video format is rejected
        let boundary = "SLABSVIDEOBOUND";
        let body = build_multipart(boundary, &[("clip.mp4", "video/mp4", b"fake-video-bytes")]);
        let req = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(header::COOKIE, &cookie_header)
            .header(header::ACCEPT, "application/json")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();
        assert_eq!(app.request(req).await.status, StatusCode::BAD_REQUEST);

        // Spoofed PNG and binary-disguised log are rejected
        for (filename, ct, bytes) in [
            (
                "fake.png",
                "image/png",
                b"<html><script>alert(1)</script></html>".as_slice(),
            ),
            ("binary.log", "text/plain", b"log\0binary\xff".as_slice()),
        ] {
            let boundary = "SLABSSPOOFBOUND";
            let body = build_multipart(boundary, &[(filename, ct, bytes)]);
            let req = Request::builder()
                .method(Method::POST)
                .uri("/support/report_bug")
                .header(header::COOKIE, &cookie_header)
                .header(header::ACCEPT, "application/json")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap();
            assert_eq!(app.request(req).await.status, StatusCode::BAD_REQUEST);
        }

        // Valid magic bytes for JPEG, WebP, and UTF-8 log succeed
        let boundary = "SLABSVALIDBOUND";
        let body = build_multipart(
            boundary,
            &[
                ("photo.jpg", "image/jpeg", &[0xFF, 0xD8, 0xFF, 0xE0, 0x00]),
                ("shot.webp", "image/webp", b"RIFF\x24\x00\x00\x00WEBP"),
                (
                    "trace.log",
                    "text/plain",
                    b"2026-12-07 ERROR request failed\n",
                ),
            ],
        );
        let req = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(header::COOKIE, &cookie_header)
            .header(header::ACCEPT, "application/json")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();
        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::CREATED);
        let payload: serde_json::Value = serde_json::from_slice(&res.bytes).unwrap();
        assert_eq!(payload["attachments"], 3);
    }

    #[tokio::test]
    async fn enforces_per_file_and_total_attachment_size_limits() {
        let app = crate::test_app().await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_size", "member", 1)
            .await
            .unwrap();
        let cookie_header = format!("{SESSION_COOKIE_NAME}={}", cookie.value());

        // Single file over 5 MiB is rejected
        let mut oversize = b"\x89PNG\r\n\x1a\n".to_vec();
        oversize.resize(5 * 1024 * 1024 + 1, b'a');
        let boundary = "SLABSOVER5M";
        let body = build_multipart(boundary, &[("huge.png", "image/png", &oversize)]);
        let req = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(header::COOKIE, &cookie_header)
            .header(header::ACCEPT, "application/json")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();
        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST);

        // 4 MiB + 4 MiB + 2.5 MiB = 10.5 MiB exceeds the 10 MiB total cap (while fitting under the 11 MiB body cap)
        let mut four_mib = b"\x89PNG\r\n\x1a\n".to_vec();
        four_mib.resize(4 * 1024 * 1024, b'b');
        let mut two_half_mib = b"\x89PNG\r\n\x1a\n".to_vec();
        two_half_mib.resize(2 * 1024 * 1024 + 512 * 1024, b'c');
        let boundary_total = "SLABSOVER10M";
        let body_total = build_multipart(
            boundary_total,
            &[
                ("a.png", "image/png", &four_mib),
                ("b.png", "image/png", &four_mib),
                ("c.png", "image/png", &two_half_mib),
            ],
        );
        let req_total = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(header::COOKIE, &cookie_header)
            .header(header::ACCEPT, "application/json")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary_total}"),
            )
            .body(Body::from(body_total))
            .unwrap();
        let res_total = app.request(req_total).await;
        assert_eq!(res_total.status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn rate_limits_bug_reports_to_five_per_fifteen_minutes() {
        let app = crate::test_app().await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_ratelimit", "member", 1)
            .await
            .unwrap();
        let cookie_header = format!("{SESSION_COOKIE_NAME}={}", cookie.value());

        for idx in 0..5 {
            let boundary = format!("SLABSRATE{idx}");
            let body = build_multipart(&boundary, &[]);
            let req = Request::builder()
                .method(Method::POST)
                .uri("/support/report_bug")
                .header(header::COOKIE, &cookie_header)
                .header(header::ACCEPT, "application/json")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap();
            let res = app.request(req).await;
            assert_eq!(res.status, StatusCode::CREATED);
        }

        let boundary = "SLABSRATE5";
        let body = build_multipart(boundary, &[]);
        let req = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(header::COOKIE, &cookie_header)
            .header(header::ACCEPT, "application/json")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();
        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn instance_wide_daily_cap_stops_reports_from_fresh_accounts() {
        let app = crate::test_app().await;
        app.ctx
            .rate_limit
            .check_cost_in(
                "bug_report_instance_day",
                "all",
                super::MAX_BUG_REPORTS_PER_DAY_GLOBAL,
                super::MAX_BUG_REPORTS_PER_DAY_GLOBAL,
                86_400,
            )
            .unwrap();
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_fresh", "member", 1)
            .await
            .unwrap();
        let boundary = "SLABSINSTANCE";
        let req = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(
                header::COOKIE,
                format!("{SESSION_COOKIE_NAME}={}", cookie.value()),
            )
            .header(header::ACCEPT, "application/json")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(build_multipart(boundary, &[])))
            .unwrap();
        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_incidents WHERE kind = 'user_bug_report'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn ignores_malicious_referer_schemes_and_protocol_relative_paths() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_member", "member").await;
        let boundary = "SLABSREF";

        for bad_referer in [
            "//evil.example/phish",
            "javascript:alert(1)",
            "/\\evil.test",
        ] {
            let body = format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nChecking referer sanitization.\r\n--{boundary}--\r\n"
            );
            let req = Request::builder()
                .method(Method::POST)
                .uri("/support/report_bug")
                .header(header::COOKIE, &cookie)
                .header(header::ACCEPT, "text/html")
                .header(header::REFERER, bad_referer)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap();
            let res = app.request(req).await;
            assert_eq!(res.status, StatusCode::CREATED);
            let html = res.text();
            assert!(html.contains("href=\"/\""));
            assert!(!html.contains("evil.example"));
            assert!(!html.contains("javascript:alert"));
        }
    }
}
