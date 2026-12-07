use axum::http::{header, HeaderMap};
use serde_json::json;
use slabs::prelude::*;
use std::time::Duration;

pub const CONFIRMATION_TTL_SECS: u64 = 48 * 3600;
pub const UNSUBSCRIBE_TTL_SECS: u64 = 365 * 86_400;

pub fn resolve_public_base_url(ctx: &AppCtx, headers: &HeaderMap) -> String {
    if let Ok(raw) = std::env::var("BEACON_PUBLIC_URL") {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            return trimmed.to_string();
        }
    }
    if let Some(host) = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| !h.is_empty() && !h.chars().any(|c| c.is_whitespace() || c.is_control()))
    {
        let proto = if ctx.config.cookie_secure
            || headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|p| p.trim().eq_ignore_ascii_case("https"))
        {
            "https"
        } else {
            "http"
        };
        return format!("{proto}://{host}");
    }
    String::new()
}

pub async fn enqueue_confirmation_email_in_tx(
    ctx: &AppCtx,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    headers: &HeaderMap,
    sub_id: &str,
    email: &str,
) -> SlabResult<()> {
    let confirm_path = ctx.auth.sign_url(
        &format!("{}?id={sub_id}", crate::routes::subscribers::confirm()),
        Duration::from_secs(CONFIRMATION_TTL_SECS),
    )?;
    let unsub_path = ctx.auth.sign_url(
        &format!("{}?id={sub_id}", crate::routes::subscribers::unsubscribe()),
        Duration::from_secs(UNSUBSCRIBE_TTL_SECS),
    )?;
    let base_url = resolve_public_base_url(ctx, headers);
    let confirm_url = format!("{base_url}{confirm_path}");
    let unsub_url = format!("{base_url}{unsub_path}");

    ctx.jobs
        .enqueue_in_tx(
            tx,
            "send_alert_email",
            json!({
                "to": email,
                "subject": "Confirm your Beacon Probes status subscription",
                "headline": "Confirm your subscription",
                "body": "Click the button below to confirm your Beacon Probes status alert subscription. This link expires in 48 hours.",
                "cta_label": "Confirm subscription",
                "cta_url": confirm_url,
                "footer_link_label": "Unsubscribe",
                "footer_link_url": unsub_url,
            }),
        )
        .await?;

    Ok(())
}
