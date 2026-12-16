use axum::http::HeaderMap;
use serde_json::json;
use slabs::prelude::*;
use std::time::Duration;

pub const CONFIRMATION_TTL_SECS: u64 = 48 * 3600;
pub const UNSUBSCRIBE_TTL_SECS: u64 = 365 * 86_400;

/// Enqueue a signed subscriber confirmation email inside an open transaction.
pub async fn enqueue_confirmation_email_in_tx(
    ctx: &AppCtx,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    headers: &HeaderMap,
    site_name: &str,
    sub_id: &str,
    email: &str,
) -> SlabResult<()> {
    let base_url = ctx.public_base_url(Some(headers));
    let confirm_url = ctx.auth.sign_absolute_url(
        &base_url,
        &format!("{}?id={sub_id}", crate::routes::subscribers::confirm()),
        Duration::from_secs(CONFIRMATION_TTL_SECS),
    )?;
    let unsub_url = ctx.auth.sign_absolute_url(
        &base_url,
        &format!("{}?id={sub_id}", crate::routes::subscribers::unsubscribe()),
        Duration::from_secs(UNSUBSCRIBE_TTL_SECS),
    )?;

    ctx.jobs
        .enqueue_in_tx(
            tx,
            "send_alert_email",
            json!({
                "to": email,
                "subject": format!("Confirm your {site_name} status subscription"),
                "headline": "Confirm your subscription",
                "body": format!("Confirm below to receive outage and recovery emails from {site_name}. This link expires in 48 hours."),
                "cta_label": "Confirm subscription",
                "cta_url": confirm_url,
                "footer_link_label": "Unsubscribe",
                "footer_link_url": unsub_url,
            }),
        )
        .await?;

    Ok(())
}
