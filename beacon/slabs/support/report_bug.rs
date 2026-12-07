use axum::{
    body::Bytes,
    extract::{Multipart, State},
    http::{header, HeaderMap, StatusCode, Uri},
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

const MIN_DESCRIPTION_CHARS: usize = 3;
const MAX_DESCRIPTION_CHARS: usize = 4_000;
const MAX_TITLE_CHARS: usize = 200;
const MAX_ATTACHMENTS: usize = 3;
const MAX_ATTACHMENT_BYTES: usize = 5 * 1024 * 1024;
const MAX_TOTAL_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
const RATE_LIMIT_MAX_REPORTS: u32 = 5;
const RATE_LIMIT_WINDOW_SECS: u64 = 900;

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

fn resolve_attachment_content_type(
    content_type: Option<&str>,
    filename: &str,
) -> SlabResult<&'static str> {
    let essence = content_type
        .and_then(|ct| ct.split(';').next())
        .map(|ct| ct.trim().to_ascii_lowercase())
        .filter(|ct| !ct.is_empty() && ct != "application/octet-stream");

    if let Some(ct) = essence {
        return match ct.as_str() {
            "image/png" => Ok("image/png"),
            "image/jpeg" | "image/jpg" => Ok("image/jpeg"),
            "image/webp" => Ok("image/webp"),
            "image/gif" => Ok("image/gif"),
            "text/plain" => Ok("text/plain"),
            _ => Err(SlabError::bad_request(
                "Unsupported attachment type. Allowed formats: PNG, JPEG, WebP, GIF, TXT, and LOG.",
            )),
        };
    }

    let ext = std::path::Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);

    match ext.as_deref() {
        Some("png") => Ok("image/png"),
        Some("jpg" | "jpeg") => Ok("image/jpeg"),
        Some("webp") => Ok("image/webp"),
        Some("gif") => Ok("image/gif"),
        Some("txt" | "log") => Ok("text/plain"),
        _ => Err(SlabError::bad_request(
            "Unsupported attachment type. Allowed formats: PNG, JPEG, WebP, GIF, TXT, and LOG.",
        )),
    }
}

fn verify_attachment_magic_bytes(content_type: &str, bytes: &[u8]) -> SlabResult<()> {
    let valid = match content_type {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => {
            bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
        }
        "text/plain" => std::str::from_utf8(bytes).is_ok() && !bytes.contains(&0),
        _ => false,
    };

    if valid {
        Ok(())
    } else {
        Err(SlabError::bad_request(
            "Attachment contents do not match the declared file type.",
        ))
    }
}

fn sanitize_referer_path(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::REFERER)?.to_str().ok()?.trim();
    if raw.is_empty() {
        return None;
    }
    let path_only = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.parse::<Uri>()
            .ok()
            .map_or_else(|| "/".to_string(), |uri| uri.path().to_string())
    } else {
        raw.split(['?', '#']).next().unwrap_or("/").to_string()
    };
    let clean: String = path_only
        .trim()
        .chars()
        .filter(|&c| !c.is_control())
        .take(256)
        .collect();
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn sanitize_line(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|c| {
            if matches!(c, '\n' | '\r' | '\t') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() > 256 {
        let mut out: String = trimmed.chars().take(253).collect();
        out.push_str("...");
        out
    } else {
        trimmed.to_string()
    }
}

fn sanitize_multiline(value: &str) -> String {
    let normalized = value.replace("\r\n", "\n").replace('\r', "\n");
    normalized
        .chars()
        .map(|c| {
            if c == '\n' {
                '\n'
            } else if c == '\t' || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

fn header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(sanitize_line)
        .filter(|v| !v.is_empty())
}

fn format_byte_size(byte_size: i64) -> String {
    let bytes = u64::try_from(byte_size).unwrap_or(0);
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn sanitize_source_file(raw: Option<&str>) -> String {
    let Some(value) = raw else {
        return "browser".to_string();
    };
    let clean: String = value
        .trim()
        .chars()
        .filter(|&c| !c.is_ascii_control() && c != '\\')
        .take(200)
        .collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() || trimmed.contains("..") {
        "browser".to_string()
    } else {
        trimmed.to_string()
    }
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

    let mut stored_attachments = Vec::with_capacity(pending_attachments.len());
    for att in pending_attachments {
        let meta = ctx
            .storage
            .put_scoped(
                "bug_report",
                &att.filename,
                Some(att.content_type),
                &att.bytes,
            )
            .await?;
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

    let (record, _) = ctx
        .incidents
        .record(IncidentInput {
            kind: "user_bug_report".to_string(),
            source_file: resolved_source_file.clone(),
            route_pattern: referer_path.clone(),
            status_code: None,
            error_message: summary.clone(),
            detail: Some(description.clone()),
            context_json: json!({
                "title": title,
                "reporter_user_id": session.user_id,
                "reporter_role": session.role,
                "referer_path": referer_path,
                "user_agent": user_agent,
                "git_sha": ctx.config.git_sha,
                "app_env": ctx.config.env.as_str(),
                "attachments": stored_attachments,
            }),
            git_sha: ctx.config.git_sha.clone(),
            custom_fingerprint: None,
        })
        .await?;

    tracing::info!(
        incident_id = %record.id,
        user_id = %session.user_id,
        attachments = stored_attachments.len(),
        "recorded user bug report"
    );

    let notify_recipients = crate::bug_report_notify_emails();
    let mut cached_org = None;
    let mut org_loaded = false;
    if !notify_recipients.is_empty() {
        let reporter: Option<(String, String)> =
            sqlx::query_as("SELECT name, email FROM users WHERE id = ?")
                .bind(&session.user_id)
                .fetch_optional(ctx.db.reader())
                .await?;
        cached_org = crate::discovered_slabs::_organizations::load_optional_organization(
            &ctx,
            &jar,
            Some(&session),
        )
        .await;
        org_loaded = true;

        let safe_summary = sanitize_line(&summary);
        let subject_summary: String = if safe_summary.chars().count() > 100 {
            let mut truncated: String = safe_summary.chars().take(97).collect();
            truncated.push_str("...");
            truncated
        } else {
            safe_summary.clone()
        };
        let mut lines = vec![
            format!("Reference ID: {}", record.id),
            format!("Status: {}", record.status),
            format!("Summary: {safe_summary}"),
        ];
        if let Some((reporter_name, reporter_email)) = reporter {
            lines.push(format!(
                "Reporter: {} ({}, {})",
                sanitize_line(&reporter_name),
                sanitize_line(&reporter_email),
                session.user_id
            ));
        } else {
            lines.push(format!("Reporter user ID: {}", session.user_id));
        }
        lines.push(format!("Account role: {}", sanitize_line(&session.role)));
        if let Some(org) = cached_org.as_ref() {
            lines.push(format!(
                "Organization: {} ({}, role: {})",
                sanitize_line(&org.name),
                org.id,
                sanitize_line(&org.role)
            ));
        }
        if let Some(ref path) = referer_path {
            lines.push(format!("Page: {}", sanitize_line(path)));
        }
        lines.push(format!("Source file: {resolved_source_file}"));
        lines.push(format!("Environment: {}", ctx.config.env.as_str()));
        if let Some(ref sha) = ctx.config.git_sha {
            lines.push(format!("Git SHA: {}", sanitize_line(sha)));
        }
        lines.push(format!("IP address: {}", sanitize_line(&ip)));
        if let Some(ref ua) = user_agent {
            lines.push(format!("User-Agent: {}", sanitize_line(ua)));
        }
        if let Some(host) = header_value(&headers, header::HOST.as_str()) {
            lines.push(format!("Host: {host}"));
        }
        if let Some(region) = header_value(&headers, "fly-region") {
            lines.push(format!("Fly region: {region}"));
        }
        if let Some(country) = header_value(&headers, "cf-ipcountry") {
            lines.push(format!("Country: {country}"));
        }
        if stored_attachments.is_empty() {
            lines.push("Attachments: None".to_string());
        } else {
            lines.push(format!("Attachments ({}):", stored_attachments.len()));
            for att in &stored_attachments {
                lines.push(format!(
                    "- {} ({}, {}, blob {})",
                    sanitize_line(&att.filename),
                    sanitize_line(&att.content_type),
                    format_byte_size(att.byte_size),
                    att.blob_id
                ));
            }
        }
        lines.push("Description:".to_string());
        lines.push(sanitize_multiline(&description));
        lines.push(format!(
            "Inspect via CLI: slabs incidents show {}",
            record.id
        ));

        let cta_path = referer_path
            .as_deref()
            .filter(|p| p.starts_with('/') && !p.starts_with("//"))
            .unwrap_or(crate::routes::status::show_status());
        let cta_url = ctx.public_url(Some(&headers), cta_path);
        let body = lines.join("\n");
        let subject = format!("New Beacon bug report: {subject_summary}");

        let mut tx = ctx.db.begin().await?;
        for recipient in notify_recipients {
            let _job_id = ctx
                .jobs
                .enqueue_in_tx(
                    &mut tx,
                    "send_alert_email",
                    json!({
                        "to": recipient,
                        "subject": subject,
                        "headline": "New bug report submitted",
                        "body": body,
                        "cta_label": "Open Beacon",
                        "cta_url": cta_url,
                    }),
                )
                .await?;
        }
        tx.commit().await?;
    }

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
    let current_org = if org_loaded {
        cached_org
    } else {
        crate::discovered_slabs::_organizations::load_optional_organization(
            &ctx,
            &jar,
            Some(&session),
        )
        .await
    };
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

    #[tokio::test]
    async fn notifies_configured_recipient_with_bug_report_details() {
        let app =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;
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

        let incident_id = crate::with_signup_notify_email(Some("signup@example.test"), async {
            crate::with_bug_report_notify_email(Some("bugs@example.test"), async {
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
                    .header(header::HOST, "beaconprobes.com")
                    .header(
                        header::REFERER,
                        "https://beaconprobes.com/dashboard?tab=monitors",
                    )
                    .header(header::USER_AGENT, "BeaconBrowser/1.0")
                    .header("fly-region", "iad")
                    .body(Body::from(body))
                    .unwrap();

                let res = app.request(req).await;
                assert_eq!(res.status, StatusCode::CREATED);
                let payload: serde_json::Value = serde_json::from_slice(&res.bytes).unwrap();
                assert_eq!(app.drain_jobs().await, 1);
                payload["id"].as_str().unwrap().to_string()
            })
            .await
        })
        .await;

        let email = app.last_sent_email().await.expect("bug report email");
        assert_eq!(email.to_addr, "bugs@example.test");
        assert_eq!(
            email.subject,
            "New Beacon bug report: Dashboard chart freezes"
        );
        let text = &email.text_body;
        assert!(text.contains(&format!("Reference ID: {incident_id}")));
        assert!(text.contains("Status: open"));
        assert!(text.contains("Summary: Dashboard chart freezes"));
        assert!(text.contains("Reporter: usr_member (usr_member@example.test, usr_member)"));
        assert!(text.contains("Account role: member"));
        assert!(text.contains("Organization: Beacon Probes (org_beacon, role: member)"));
        assert!(text.contains("Page: /dashboard"));
        assert!(text.contains("Source file: slabs/_layout.rs"));
        assert!(text.contains("Host: beaconprobes.com"));
        assert!(text.contains("User-Agent: BeaconBrowser/1.0"));
        assert!(text.contains("Fly region: iad"));
        assert!(text.contains("Attachments (1):"));
        assert!(text.contains("- chart.png (image/png, 22 B, blob blb_"));
        assert!(text.contains("Expected 24h latency chart to render."));
        assert!(text.contains("Instead the panel stayed blank."));
        assert!(text.contains(&format!(
            "Inspect via CLI: slabs incidents show {incident_id}"
        )));
        assert!(text.contains("Open Beacon: https://beaconprobes.com/dashboard"));
        let html = email.html_body.as_deref().expect("html_body");
        assert!(html.contains("href=\"https://beaconprobes.com/dashboard\""));
    }

    #[tokio::test]
    async fn falls_back_to_signup_notify_email_when_bug_report_email_is_unset() {
        let app =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;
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

        crate::with_signup_notify_email(Some("owner@example.test"), async {
            crate::with_bug_report_notify_email(None, async {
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
                    .body(Body::from(body))
                    .unwrap();

                let res = app.request(req).await;
                assert_eq!(res.status, StatusCode::CREATED);
                assert_eq!(app.drain_jobs().await, 1);
            })
            .await;
        })
        .await;

        let email = app.last_sent_email().await.expect("fallback email");
        assert_eq!(email.to_addr, "owner@example.test");
        assert_eq!(
            email.subject,
            "New Beacon bug report: Alert email link returned 404."
        );
        assert!(email.text_body.contains("Attachments: None"));
        assert!(email
            .text_body
            .contains("Open Beacon: https://beaconprobes.com/dashboard"));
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

        crate::with_signup_notify_email(None, async {
            crate::with_bug_report_notify_email(None, async {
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
                    .body(Body::from(body))
                    .unwrap();

                let res = app.request(req).await;
                assert_eq!(res.status, StatusCode::CREATED);
                assert_eq!(app.drain_jobs().await, 0);
            })
            .await;
        })
        .await;

        assert!(app.sent_emails().await.is_empty());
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
}
