use serde::Deserialize;
use serde_json::Value;
use slabs::prelude::*;

pub fn job() -> JobDef {
    JobDef::new("send_welcome_email", run)
        .queue("mail")
        .summary("Send a welcome email when a new user joins Campfire")
}

#[derive(Debug, Deserialize)]
struct Payload {
    user_id: String,
    account_name: String,
}

async fn run(ctx: AppCtx, raw: Value) -> SlabResult<()> {
    let payload: Payload = serde_json::from_value(raw)
        .map_err(|e| SlabError::bad_request(format!("invalid payload: {e}")))?;

    let user: Option<(String, String, String)> =
        sqlx::query_as("SELECT name, handle, email FROM users WHERE id = ?")
            .bind(&payload.user_id)
            .fetch_optional(ctx.db.pool())
            .await?;

    let Some((name, handle, email)) = user else {
        return Ok(());
    };

    let from = std::env::var("SLABS_MAIL_FROM")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| ctx.mail.default_from().to_string());

    ctx.mail
        .send(Email {
            from,
            to: email,
            subject: format!("Welcome to {}!", payload.account_name),
            text_body: format!(
                "Hi {name} (@{handle}),\n\nWelcome to {} on Campfire (powered by Slabs)!",
                payload.account_name
            ),
            html_body: None,
        })
        .await?;

    Ok(())
}
