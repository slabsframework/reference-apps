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
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let email = input.email.trim().to_lowercase();
    let mut v = Validate::new();
    v.required("email", &email).max_len("email", &email, 254);
    v.finish()?;
    if !email.contains('@') {
        return Err(SlabError::validation(
            "email",
            "must be a valid email address",
        ));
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

    let issued = ctx.auth.issue_magic_link(&email, purpose, 15).await?;

    let from = std::env::var("SLABS_MAIL_FROM")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| ctx.mail.default_from().to_string());

    ctx.mail
        .send(Email {
            from,
            to: issued.email.clone(),
            subject: format!("Your Fizzy sign-in code: {}", issued.code),
            text_body: format!(
                "Enter this 6-character code to continue in Fizzy:\n\n  {}\n\nExpires at {}.",
                issued.code, issued.expires_at
            ),
            html_body: None,
        })
        .await?;

    Ok((StatusCode::CREATED, Json(Output { sent: true })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn uniform_response_does_not_leak_account_existence() {
        let app = crate::test_app().await;

        let new_res = app
            .post_json(
                "/api/auth/magic-link",
                &json!({ "email": "new@example.com" }),
            )
            .await;
        assert_eq!(new_res.status, StatusCode::CREATED);
        let new_body: Value = new_res.json();
        assert_eq!(new_body, json!({ "sent": true }));

        let code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let consume = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "new@example.com", "code": code, "name": "New User" }),
            )
            .await;
        assert_eq!(consume.status, StatusCode::OK);

        let existing_res = app
            .post_json(
                "/api/auth/magic-link",
                &json!({ "email": "new@example.com" }),
            )
            .await;
        assert_eq!(existing_res.status, StatusCode::CREATED);
        let existing_body: Value = existing_res.json();
        assert_eq!(existing_body, json!({ "sent": true }));
    }
}
