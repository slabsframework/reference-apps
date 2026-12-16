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

const MIN_DESCRIPTION_CHARS: usize = 3;
const MAX_DESCRIPTION_CHARS: usize = 4_000;
const MAX_TITLE_CHARS: usize = 200;
const MAX_ATTACHMENTS: usize = 3;
const MAX_ATTACHMENT_BYTES: usize = 5 * 1024 * 1024;
const MAX_TOTAL_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
const MAX_BUG_REPORT_STORAGE_BYTES: i64 = 256 * 1024 * 1024;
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

/// Render a zero-JS, responsive bug-report form posting multipart data to `/support/report_bug`.
pub fn bug_report_form(source_file: &str) -> Markup {
    maud! {
        form
            method="post"
            action=(crate::routes::support::report_bug())
            enctype="multipart/form-data"
            class="form grid gap-4 w-full max-w-2xl"
        {
            input type="hidden" name="source_file" value=(source_file);
            div class="grid gap-1.5" {
                label for="bug-report-title" class="label" { "Summary, optional" }
                input
                    id="bug-report-title"
                    name="title"
                    type="text"
                    maxlength="200"
                    placeholder="Short summary of what went wrong"
                    class="wb-input w-full";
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
                    class="wb-input wb-textarea w-full" {}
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
                    accept="image/png,image/jpeg,image/webp,image/gif,text/plain,.txt,.log"
                    aria-describedby="bug-report-attachments-hint"
                    class="wb-input w-full";
                p id="bug-report-attachments-hint" class="text-xs text-muted-foreground" {
                    "PNG, JPEG, WebP, GIF, TXT, and LOG. Up to 5 MiB per file, 10 MiB total."
                }
            }
            button type="submit" class="wb-btn wb-btn-positive w-full sm:w-auto justify-self-start" {
                "Submit bug report"
            }
        }
    }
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
        raw.parse::<Uri>().ok()?.path().to_string()
    } else if raw.starts_with('/') {
        raw.split(['?', '#']).next().unwrap_or("").to_string()
    } else {
        return None;
    };
    let clean: String = path_only
        .trim()
        .chars()
        .filter(|&c| !c.is_control())
        .take(256)
        .collect();
    if clean.is_empty()
        || !clean.starts_with('/')
        || clean.starts_with("//")
        || clean.contains('\\')
    {
        None
    } else {
        Some(clean)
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
    ctx.rate_limit.check_in(
        "bug_report_ip",
        &ip.to_string(),
        u64::from(RATE_LIMIT_MAX_REPORTS),
        RATE_LIMIT_WINDOW_SECS,
    )?;
    ctx.rate_limit.check_in(
        "bug_report_user",
        &session.user_id,
        u64::from(RATE_LIMIT_MAX_REPORTS),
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

    if !pending_attachments.is_empty() {
        let used = ctx.storage.scope_usage_bytes("bug_report").await?;
        if used.saturating_add(i64::try_from(total_attachment_bytes).unwrap_or(i64::MAX))
            > MAX_BUG_REPORT_STORAGE_BYTES
        {
            return Err(SlabError::payload_too_large(
                "Bug report attachment storage is full. Submit the report without attachments.",
            ));
        }
    }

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
            source_file: resolved_source_file,
            route_pattern: referer_path.clone(),
            status_code: None,
            error_message: summary,
            detail: Some(description),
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

    let return_href = referer_path
        .as_deref()
        .unwrap_or_else(|| crate::routes::web::show_bookshelf());
    let confirmation = maud! {
        div class="wb-page items-center justify-center px-4 py-12" {
            main id="main" class="w-full max-w-xl" {
                section class="wb-panel wb-shadow w-full flex flex-col gap-4" {
                    header class="space-y-1" {
                        h1 class="text-xl sm:text-2xl font-extrabold tracking-tight m-0" {
                            "Bug report submitted"
                        }
                        p class="text-sm text-muted-foreground m-0" {
                            "Your report and diagnostics were recorded in the Writebook incident inbox."
                        }
                    }
                    p class="text-sm text-muted-foreground m-0" {
                        "Reference ID: "
                        code class="rounded bg-muted px-2 py-0.5 text-xs font-mono text-foreground" translate="no" {
                            (record.id)
                        }
                    }
                    div {
                        a href=(return_href) class="wb-btn wb-btn-small" { "Back" }
                    }
                }
            }
        }
    };

    if htmx::is_htmx(&headers) {
        return Ok((StatusCode::CREATED, confirmation).into_response());
    }

    Ok((
        StatusCode::CREATED,
        crate::discovered_slabs::_layout::page(
            &ctx,
            "Bug report submitted · Writebook",
            Some("Your bug report has been recorded."),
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
    async fn records_bug_report_with_isolated_attachment() {
        let app = crate::test_app().await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_reporter", "admin", 1)
            .await
            .unwrap();
        let cookie_header = format!("{SESSION_COOKIE_NAME}={}", cookie.value());

        let boundary = "SLABSBUGBOUNDARY";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nBroken TOC toggle\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nSwitching from grid to list view stalls on Safari.\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"source_file\"\r\n\r\nslabs/web/show_book_page.rs\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"attachments\"; filename=\"shot.png\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(b"\x89PNG\r\n\x1a\nfake-png-bytes");
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let req = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(header::COOKIE, &cookie_header)
            .header(header::ACCEPT, "application/json")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header(
                header::REFERER,
                "https://writebook.example.com/b/bok_1/guide?token=secret",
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
        assert_eq!(inc.source_file, "slabs/web/show_book_page.rs");
        assert_eq!(inc.route_pattern.as_deref(), Some("/b/bok_1/guide"));

        let ctx_val: serde_json::Value = serde_json::from_str(&inc.context_json).unwrap();
        assert_eq!(ctx_val["reporter_user_id"], "usr_reporter");
        assert_eq!(ctx_val["referer_path"], "/b/bok_1/guide");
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

        // Bug report attachment must never leak through /uploads/{blob_id}, even to admins
        assert_eq!(
            app.get_with_cookie(&format!("/uploads/{blob_id}"), &cookie_header)
                .await
                .status,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn rejects_attachments_when_bug_report_storage_is_full() {
        let app = crate::test_app().await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_reporter", "admin", 1)
            .await
            .unwrap();
        let cookie_header = format!("{SESSION_COOKIE_NAME}={}", cookie.value());

        sqlx::query(
            "INSERT INTO slabs_blobs (id, filename, content_type, byte_size, checksum_sha256, storage_key, scope, created_at)
             VALUES ('blb_full', 'big.png', 'image/png', ?, 'x', 'full-key', 'bug_report', '2026-01-01T00:00:00Z')",
        )
        .bind(super::MAX_BUG_REPORT_STORAGE_BYTES)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let boundary = "SLABSFULLBOUNDARY";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nUpload stalls on the cover page.\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"attachments\"; filename=\"shot.png\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(b"\x89PNG\r\n\x1a\nfake-png-bytes");
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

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
        assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn browser_submission_renders_writebook_confirmation() {
        let app = crate::test_app().await;
        let (_session, cookie) = app
            .ctx
            .auth
            .create_session("usr_reporter2", "member", 1)
            .await
            .unwrap();

        let boundary = "SLABSHTMLBUG";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nReader sidebar overlaps caption.\r\n--{boundary}--\r\n"
        );
        let req = Request::builder()
            .method(Method::POST)
            .uri("/support/report_bug")
            .header(
                header::COOKIE,
                format!("{SESSION_COOKIE_NAME}={}", cookie.value()),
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
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("Bug report submitted"));
    }

    #[test]
    fn magic_bytes_validation_checks_all_supported_formats() {
        assert!(super::verify_attachment_magic_bytes("image/png", b"\x89PNG\r\n\x1a\n").is_ok());
        assert!(super::verify_attachment_magic_bytes("image/jpeg", &[0xFF, 0xD8, 0xFF]).is_ok());
        assert!(super::verify_attachment_magic_bytes("image/gif", b"GIF89a").is_ok());
        assert!(
            super::verify_attachment_magic_bytes("image/webp", b"RIFF\x24\x00\x00\x00WEBP").is_ok()
        );
        assert!(super::verify_attachment_magic_bytes("text/plain", b"hello\n").is_ok());
        assert!(super::verify_attachment_magic_bytes("image/png", b"<html>bad</html>").is_err());
        assert!(super::verify_attachment_magic_bytes("text/plain", b"abc\0def").is_err());
        assert!(super::resolve_attachment_content_type(Some("video/mp4"), "clip.mp4").is_err());
        assert!(super::resolve_attachment_content_type(Some("video/webm"), "clip.webm").is_err());
    }

    #[test]
    fn sanitize_referer_rejects_unsafe_schemes_and_protocol_relative_paths() {
        for bad in [
            "javascript:alert(1)",
            "//evil.example/phish",
            "https://evil.example//evil.example/phish",
            "/books\\evil",
            "data:text/html,<script>alert(1)</script>",
        ] {
            let mut headers = axum::http::HeaderMap::new();
            headers.insert(header::REFERER, bad.parse().unwrap());
            assert_eq!(super::sanitize_referer_path(&headers), None, "input: {bad}");
        }

        let mut ok_headers = axum::http::HeaderMap::new();
        ok_headers.insert(
            header::REFERER,
            "https://books.example.com/1/handbook?token=secret"
                .parse()
                .unwrap(),
        );
        assert_eq!(
            super::sanitize_referer_path(&ok_headers).as_deref(),
            Some("/1/handbook")
        );
    }
}
