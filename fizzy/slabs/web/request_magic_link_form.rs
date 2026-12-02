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

async fn handle(State(ctx): State<AppCtx>, Form(input): Form<Input>) -> SlabResult<Markup> {
    let email = input.email.trim().to_lowercase();
    if !email.contains('@') {
        return Ok(maud! { span class="text-destructive" { "Please enter a valid email." } });
    }

    let issued = ctx.auth.issue_magic_link(&email, "sign_in", 15).await?;
    ctx.mail
        .send(Email {
            from: ctx.mail.default_from().to_string(),
            to: issued.email.clone(),
            subject: format!("Your Fizzy sign-in code: {}", issued.code),
            text_body: format!("Enter this 6-character code: {}", issued.code),
            html_body: None,
        })
        .await?;

    Ok(maud! {
        "Code sent to " strong { (issued.email) } "! Check "
        a class="underline" href="/_slabs/mail" target="_blank" { "/_slabs/mail" } "."
    })
}
