use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/auth/magic-link", handle)
        .name("auth.request_magic_link")
        .summary("Issue a 6-character passwordless magic link code and send it via slabs-mail")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub email: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub sent: bool,
    pub email: String,
    pub purpose: String,
    pub expires_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let email = input.email.trim().to_lowercase();
    if !email.contains('@') {
        return Err(SlabError::validation(
            "email",
            "must be a valid email address",
        ));
    }

    ctx.rate_limit
        .check(&format!("magic_link:{email}"), 5, 60)?;

    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(ctx.db.pool())
        .await?;

    let purpose = if existing.is_some() {
        "sign_in"
    } else {
        "sign_up"
    };

    let issued = ctx.auth.issue_magic_link(&email, purpose, 15).await?;

    ctx.mail
        .send(Email {
            from: ctx.mail.default_from().to_string(),
            to: issued.email.clone(),
            subject: format!("Your Fizzy sign-in code: {}", issued.code),
            text_body: format!(
                "Enter this 6-character code to continue in Fizzy:\n\n  {}\n\nExpires at {}.",
                issued.code, issued.expires_at
            ),
            html_body: None,
        })
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(Output {
            sent: true,
            email: issued.email,
            purpose: issued.purpose,
            expires_at: issued.expires_at,
        }),
    ))
}
