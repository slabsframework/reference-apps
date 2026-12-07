use axum::http::HeaderMap;
use serde_json::json;
use slabs::prelude::*;
use std::time::Duration;

pub const CONFIRMATION_TTL_SECS: u64 = 48 * 3600;
pub const UNSUBSCRIBE_TTL_SECS: u64 = 365 * 86_400;

pub fn resolve_public_base_url(ctx: &AppCtx, headers: &HeaderMap) -> String {
    crate::public_base_url(ctx, Some(headers))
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
    let confirm_url = crate::public_url(ctx, Some(headers), &confirm_path);
    let unsub_url = crate::public_url(ctx, Some(headers), &unsub_path);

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
