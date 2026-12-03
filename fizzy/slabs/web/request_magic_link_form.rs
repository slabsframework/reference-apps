use axum::{extract::State, Form};
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/magic-link", handle)
        .name("web.request_magic_link_form")
        .summary("HTMX form action issuing a 6-character magic link code")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub email: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    Form(input): Form<Input>,
) -> SlabResult<Markup> {
    let email = input.email.trim().to_lowercase();
    if email.is_empty() || email.len() > 254 || !email.contains('@') {
        return Ok(maud! { span class="text-destructive" { "Please enter a valid email." } });
    }

    ctx.rate_limit.check_pair(
        &format!("magic_req:ip:{ip}"),
        20,
        &format!("magic_req:email:{email}"),
        5,
        60,
    )?;

    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(ctx.db.pool())
        .await?;

    let purpose = if existing.is_some() {
        "sign_in"
    } else {
        "sign_up"
    };

    let from = std::env::var("SLABS_MAIL_FROM")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| ctx.mail.default_from().to_string());

    let issued = ctx.auth.issue_magic_link(&email, purpose, 15).await?;
    ctx.mail
        .send(Email {
            from,
            to: issued.email.clone(),
            subject: format!("Your Fizzy sign-in code: {}", issued.code),
            text_body: format!("Enter this 6-character code: {}", issued.code),
            html_body: None,
        })
        .await?;

    Ok(maud! {
        "If that email is valid, a sign-in code has been sent."
        @if ctx.config.env.is_dev_or_test() {
            " Check "
            a class="underline" href="/_slabs/mail" target="_blank" { "/_slabs/mail" }
            "."
        }
    })
}
