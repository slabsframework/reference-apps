use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;
use std::time::Duration;

pub fn slab() -> SlabDef {
    SlabDef::post("/subscribe", handle)
        .name("subscribers.subscribe")
        .summary("Subscribe an email address to Beacon status alerts")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct SubscribeInput {
    pub email: String,
}

#[derive(Debug, Serialize)]
struct SubscribeOutput {
    status: &'static str,
    email: String,
}

fn resolve_public_base_url(ctx: &AppCtx, headers: &HeaderMap) -> String {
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

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<SubscribeInput>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_ascii_lowercase();
    let mut v = Validate::new();
    v.email("email", &email);
    v.finish()?;

    ctx.rate_limit.check(&format!("subscribe:{ip}"), 20, 300)?;

    let new_id = id::new("sub");
    let now = ctx.clock.now_rfc3339();

    let mut tx = ctx.db.begin().await?;
    sqlx::query(
        "INSERT OR IGNORE INTO subscribers (id, email, confirmed, created_at)
         VALUES (?, ?, 0, ?)",
    )
    .bind(&new_id)
    .bind(&email)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let (sub_id,): (String,) = sqlx::query_as("SELECT id FROM subscribers WHERE email = ?")
        .bind(&email)
        .fetch_one(&mut *tx)
        .await?;

    let confirm_path = ctx.auth.sign_url(
        &format!("/subscribe/confirm?id={sub_id}"),
        Duration::from_secs(48 * 3600),
    )?;
    let unsub_path = ctx.auth.sign_url(
        &format!("/subscribe/unsubscribe?id={sub_id}"),
        Duration::from_secs(365 * 86_400),
    )?;
    let base_url = resolve_public_base_url(&ctx, &headers);
    let confirm_url = format!("{base_url}{confirm_path}");
    let unsub_url = format!("{base_url}{unsub_path}");

    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "send_alert_email",
            json!({
                "to": email,
                "subject": "Confirm your Beacon status subscription",
                "headline": "Confirm your subscription",
                "body": "Click the button below to confirm your Beacon status alert subscription. This link expires in 48 hours.",
                "cta_label": "Confirm subscription",
                "cta_url": confirm_url,
                "footer_link_label": "Unsubscribe",
                "footer_link_url": unsub_url,
            }),
        )
        .await?;

    tx.commit().await?;

    if wants_json(&headers) {
        return Ok((
            StatusCode::ACCEPTED,
            Json(SubscribeOutput {
                status: "pending_confirmation",
                email,
            }),
        )
            .into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        crate::routes::status::show_status(),
        &Flash::success("Check your inbox for a confirmation link."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    #[tokio::test]
    async fn subscribes_valid_email_and_enqueues_signed_confirmation_email() {
        let app = crate::test_app().await;

        let res = app
            .post_plain_form("/subscribe", "email=alerts%40example.com")
            .await;
        res.assert_redirect("/");

        let processed = app.drain_jobs().await;
        assert_eq!(processed, 1);

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, "alerts@example.com");
        assert_eq!(emails[0].subject, "Confirm your Beacon status subscription");
        assert!(emails[0].text_body.contains("/subscribe/confirm?id=sub_"));
        assert!(emails[0].text_body.contains("&sig="));
        assert!(emails[0]
            .text_body
            .contains("/subscribe/unsubscribe?id=sub_"));
        let html = emails[0]
            .html_body
            .as_deref()
            .expect("html_body should be present");
        assert!(html.contains("Confirm subscription"));
        assert!(html.contains("href=\"/subscribe/confirm?id=sub_"));
        assert!(html.contains("href=\"/subscribe/unsubscribe?id=sub_"));
    }

    #[tokio::test]
    async fn rejects_invalid_email_with_422() {
        let app = crate::test_app().await;
        let res = app
            .post_plain_form("/subscribe", "email=not-an-email")
            .await;
        res.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    }
}
