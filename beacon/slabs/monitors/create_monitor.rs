use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{
    infer_name_from_url, normalize_monitor_url, parse_monitor_auth_header, status_matches,
};
use crate::discovered_slabs::_limits::{STATUS_REALTIME_TOPIC, STATUS_SUMMARY_CACHE_KEY};

pub fn slab() -> SlabDef {
    SlabDef::post("/monitors", handle)
        .name("monitors.create")
        .summary("Add a website or endpoint to monitor from a URL")
}

#[derive(Debug, Deserialize)]
pub struct CreateMonitorInput {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub expected_status: String,
    #[serde(default)]
    pub auth_header: String,
    #[serde(default)]
    pub return_to: String,
}

fn validate_http_url(v: &mut Validate, url: &str) {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        v.push("url", "must start with https:// or http://");
        return;
    }
    if trimmed.len() > 2048 {
        v.push("url", "must be 2048 characters or fewer");
        return;
    }
    if trimmed.chars().any(char::is_whitespace) {
        v.push("url", "must not contain spaces");
        return;
    }
    let after_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or("");
    let host_port = after_scheme.split('/').next().unwrap_or("");
    if host_port.is_empty() || host_port.contains('@') {
        v.push("url", "must include a valid hostname");
    }
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    SlabForm(input): SlabForm<CreateMonitorInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("monitor_create", &session.user_id, 20, 300)?;

    let url = normalize_monitor_url(&input.url);
    let name = {
        let trimmed = input.name.trim();
        if trimmed.is_empty() {
            infer_name_from_url(&url)
        } else {
            trimmed.to_string()
        }
    };
    let method = match input.method.trim().to_ascii_uppercase().as_str() {
        "HEAD" => "HEAD".to_string(),
        _ => "GET".to_string(),
    };
    let expected_status: i64 = if input.expected_status.trim().is_empty() {
        0
    } else {
        match input.expected_status.trim().parse::<i64>() {
            Ok(code) if (100..=599).contains(&code) => code,
            _ => {
                if htmx::wants_html(&headers) {
                    return Ok(htmx::flash_redirect(
                        &ctx.auth,
                        &headers,
                        jar,
                        crate::routes::monitors::list_monitors(),
                        &Flash::error(
                            "Expected HTTP status must be a number between 100 and 599, or left blank for any 2xx.",
                        ),
                    ));
                }
                return Err(SlabError::validation(
                    "expected_status",
                    "must be between 100 and 599",
                ));
            }
        }
    };

    let mut v = Validate::new();
    validate_http_url(&mut v, &url);
    v.min_len("name", &name, 1).max_len("name", &name, 80);

    let auth_header_clean = input.auth_header.trim();
    let auth_header_enc = if auth_header_clean.is_empty() {
        None
    } else {
        match parse_monitor_auth_header(auth_header_clean) {
            Ok(_) => Some(ctx.auth.encrypt_str("monitor_auth", auth_header_clean)?),
            Err(_) => {
                v.push(
                    "auth_header",
                    "must be a valid Authorization or X-Api-Key header",
                );
                None
            }
        }
    };

    if let Err(err) = v.finish() {
        let fallback = safe_return_path(&input.return_to, crate::routes::monitors::list_monitors());
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                fallback,
                &Flash::error("Enter a valid website URL (for example, https://example.com)."),
            ));
        }
        return Err(err);
    }

    let monitor_id = id::new("mon");
    let slug = format!(
        "{}-{}",
        crate::discovered_slabs::_limits::slugify(&name),
        &monitor_id[4..10]
    );
    let raw_ping_token = ctx.auth.generate_short_code(24);
    let ping_token_hash = ctx.auth.hash_token(&raw_ping_token);
    let ping_token_enc = ctx.auth.encrypt_str("monitor_ping", &raw_ping_token)?;
    let now = ctx.clock.now_rfc3339();

    let mut tx = ctx.db.begin().await?;
    let (max_pos,): (Option<f64>,) = sqlx::query_as("SELECT MAX(position) FROM monitors")
        .fetch_one(&mut *tx)
        .await?;
    let next_position = max_pos.unwrap_or(0.0) + 100.0;

    sqlx::query(
        "INSERT INTO monitors \
         (id, name, slug, url, method, expected_status, interval_secs, auth_header_enc, \
          ping_token_hash, ping_token_enc, position, status, enabled, created_by, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, 60, ?, ?, ?, ?, 'pending', 1, ?, ?, ?)",
    )
    .bind(&monitor_id)
    .bind(&name)
    .bind(&slug)
    .bind(&url)
    .bind(&method)
    .bind(expected_status)
    .bind(&auth_header_enc)
    .bind(&ping_token_hash)
    .bind(&ping_token_enc)
    .bind(next_position)
    .bind(&session.user_id)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "monitor.created",
            "monitor",
            &monitor_id,
            &json!({ "name": name, "url": url, "method": method }),
        )
        .await?;

    if cfg!(test) {
        ctx.jobs
            .enqueue_with_options_in_tx(
                &mut tx,
                "check_monitors",
                "checks",
                json!({ "monitor_id": monitor_id }),
                2,
                0,
            )
            .await?;
    }

    tx.commit().await?;

    // In production, run an immediate first check so the user sees a live result right away.
    let flash_message = if cfg!(not(test)) {
        match run_initial_check(
            &ctx,
            &monitor_id,
            &name,
            &url,
            &method,
            expected_status,
            auth_header_enc.as_deref(),
        )
        .await
        {
            Ok(Some((code, latency_ms))) => {
                format!("Now monitoring {name}. First check passed (HTTP {code}, {latency_ms} ms).")
            }
            Ok(None) => {
                format!("Now monitoring {name}. First check failed; retrying in 60 seconds.")
            }
            Err(_) => format!("Now monitoring {name}."),
        }
    } else {
        format!("Now monitoring {name}.")
    };

    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    let dest = safe_return_path(&input.return_to, crate::routes::monitors::list_monitors());
    if wants_json(&headers) {
        return Ok((
            StatusCode::CREATED,
            axum::Json(json!({ "id": monitor_id, "name": name, "url": url })),
        )
            .into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        dest,
        &Flash::success(flash_message),
    ))
}

async fn run_initial_check(
    ctx: &AppCtx,
    monitor_id: &str,
    monitor_name: &str,
    url: &str,
    method: &str,
    expected_status: i64,
    auth_header_enc: Option<&str>,
) -> SlabResult<Option<(i64, i64)>> {
    let mut req = if method == "HEAD" {
        ctx.http_client().head(url)
    } else {
        ctx.http_client().get(url)
    }
    .header("user-agent", "BeaconProbes/1.0")
    .timeout(std::time::Duration::from_secs(3));

    if let Some(enc) = auth_header_enc {
        if let Ok(raw) = ctx.auth.decrypt_str("monitor_auth", enc) {
            if let Ok((h_name, h_val)) = parse_monitor_auth_header(&raw) {
                req = req.header(h_name, h_val);
            }
        }
    }

    let started = std::time::Instant::now();
    let resp = req.send().await;
    let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(0);
    let now = ctx.clock.now_rfc3339();
    let check_id = id::new("chk");

    let (status, status_code, error_message) = match resp {
        Ok(r) => {
            let code = i64::from(r.status().as_u16());
            if status_matches(code, expected_status) {
                ("up", Some(code), None)
            } else {
                ("down", Some(code), Some(format!("HTTP {code}")))
            }
        }
        Err(err) => (
            "down",
            None,
            Some(slabs::redact::redact_text(&err.to_string())),
        ),
    };

    let mut tx = ctx.db.begin().await?;
    sqlx::query(
        "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, error_message, checked_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&check_id)
    .bind(monitor_id)
    .bind(status)
    .bind(status_code)
    .bind(latency_ms)
    .bind(&error_message)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE monitors \
         SET status = ?, last_status_code = ?, last_latency_ms = ?, last_checked_at = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(status)
    .bind(status_code)
    .bind(latency_ms)
    .bind(&now)
    .bind(&now)
    .bind(monitor_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    ctx.realtime.publish_json(
        STATUS_REALTIME_TOPIC,
        "status_update",
        &json!({
            "kind": "probe",
            "monitor_id": monitor_id,
            "monitor_name": monitor_name,
            "status": status,
            "status_code": status_code,
            "latency_ms": latency_ms,
            "checked_at": now,
        }),
    );

    Ok(if status == "up" {
        status_code.map(|c| (c, latency_ms))
    } else {
        None
    })
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn creates_monitor_from_single_url_with_inferred_name_and_ping_token() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        app.post_plain_form_with_cookie("/monitors", &cookie, "url=proofwrite.com")
            .await
            .assert_redirect("/monitors");

        let (name, url, expected_status, ping_hash): (String, String, i64, Option<String>) =
            sqlx::query_as(
                "SELECT name, url, expected_status, ping_token_hash FROM monitors WHERE url = 'https://proofwrite.com'",
            )
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(name, "Proofwrite");
        assert_eq!(url, "https://proofwrite.com");
        assert_eq!(expected_status, 0);
        assert!(ping_hash.is_some());
    }
}
