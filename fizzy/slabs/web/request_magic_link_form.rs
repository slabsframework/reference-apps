use axum::{extract::State, Form};
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/magic-link", handle)
        .name("web.request_magic_link_form")
        .summary("HTMX form action issuing a 6-character magic link code")
        .public()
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
        .fetch_optional(ctx.db.reader())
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

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };

    #[tokio::test]
    async fn validates_email_and_sends_magic_link_email_via_form() {
        let app = crate::test_app().await;

        let bad_req = Request::builder()
            .method(Method::POST)
            .uri("/web/magic-link")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("email=not-an-email"))
            .unwrap();
        let bad_res = app.request(bad_req).await;
        assert_eq!(bad_res.status, StatusCode::OK);
        assert!(bad_res.text().contains("Please enter a valid email."));
        assert!(app.sent_emails().await.is_empty());

        let good_req = Request::builder()
            .method(Method::POST)
            .uri("/web/magic-link")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("email=magic%40example.com"))
            .unwrap();
        let good_res = app.request(good_req).await;
        assert_eq!(good_res.status, StatusCode::OK);
        assert!(good_res
            .text()
            .contains("If that email is valid, a sign-in code has been sent."));

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, "magic@example.com");
        let code = emails[0].subject.rsplit(": ").next().unwrap();
        assert_eq!(code.len(), 6);
    }
}
