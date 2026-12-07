//! Pure parsing and sanitizing helpers for bug report submissions.

use axum::http::{header, HeaderMap, Uri};
use slabs::prelude::*;

pub fn resolve_attachment_content_type(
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

pub fn verify_attachment_magic_bytes(content_type: &str, bytes: &[u8]) -> SlabResult<()> {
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

pub fn sanitize_referer_path(headers: &HeaderMap) -> Option<String> {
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

pub fn sanitize_line(value: &str) -> String {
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

pub fn sanitize_multiline(value: &str) -> String {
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

pub fn format_byte_size(byte_size: i64) -> String {
    let bytes = u64::try_from(byte_size).unwrap_or(0);
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn sanitize_source_file(raw: Option<&str>) -> String {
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
