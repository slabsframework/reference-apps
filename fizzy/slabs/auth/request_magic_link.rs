use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/auth/magic-link", handle)
        .name("auth.request_magic_link")
        .summary("Issue and email a 6-digit sign-in code")
        .public()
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
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let email = input.email.trim().to_lowercase();
    let mut v = Validate::new();
    v.email("email", &email);
    v.finish()?;

    ctx.rate_limit
        .check_in("magic_req_ip", &ip.to_string(), 20, 60)?;
    ctx.rate_limit.check_in("magic_req_email", &email, 5, 60)?;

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

    let html_doc = html::email_layout(
        "Your Fizzy sign-in code",
        maud! {
            h1 style="margin:0 0 12px;font-size:20px;line-height:1.3;color:#18181b;" {
                "Sign in to Fizzy"
            }
            p style="margin:0 0 16px;color:#3f3f46;line-height:1.5;" {
                "Enter this 6-digit code to sign in:"
            }
            p style="margin:0 0 16px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:28px;font-weight:800;letter-spacing:0.25em;color:#18181b;" {
                (issued.code)
            }
            p style="margin:0;font-size:12px;color:#71717a;" {
                "This code expires at " (issued.expires_at) "."
            }
        },
    );

    ctx.mail
        .send_with_quota(
            Email {
                from: ctx.mail.default_from().to_string(),
                to: issued.email.clone(),
                subject: format!("Your Fizzy sign-in code: {}", issued.code),
                text_body: format!(
                    "Enter this 6-digit code to sign in to Fizzy:\n\n  {}\n\nExpires at {}.",
                    issued.code, issued.expires_at
                ),
                html_body: Some(html_doc.into_string()),
            },
            None,
            true,
        )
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

        let sent = app.sent_emails().await;
        let code = sent[0].subject.rsplit(": ").next().unwrap().to_string();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|byte| byte.is_ascii_digit()));
        assert!(sent[0].text_body.contains(&code));
        let html = sent[0]
            .html_body
            .as_deref()
            .expect("magic link email should include HTML layout");
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains(&code));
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

    #[tokio::test]
    async fn throttles_per_email_without_blocking_other_emails() {
        let app = crate::test_app().await;
        let send = |email: &'static str| {
            let app = &app;
            async move {
                app.post_json("/api/auth/magic-link", &json!({ "email": email }))
                    .await
                    .status
            }
        };

        for _ in 0..5 {
            assert_eq!(send("flood@example.com").await, StatusCode::CREATED);
        }
        assert_eq!(
            send("flood@example.com").await,
            StatusCode::TOO_MANY_REQUESTS
        );
        // Each email has its own bucket, so a flood on one address leaves others alone.
        assert_eq!(send("other@example.com").await, StatusCode::CREATED);
    }
}
