use serde::Deserialize;
use serde_json::Value;
use slabs::prelude::*;

use crate::discovered_slabs::_limits::mail_scope;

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

    let user: Option<(String, String, String, String)> =
        sqlx::query_as("SELECT name, handle, email, account_id FROM users WHERE id = ?")
            .bind(&payload.user_id)
            .fetch_optional(ctx.db.reader())
            .await?;

    let Some((name, handle, email, account_id)) = user else {
        return Ok(());
    };

    let subject = format!("Welcome to {}!", payload.account_name);
    let html_doc = html::email_layout(
        &subject,
        maud! {
            h1 style="margin:0 0 12px;font-size:20px;line-height:1.3;color:#18181b;" {
                "Welcome to " (payload.account_name) "!"
            }
            p style="margin:0 0 12px;color:#3f3f46;line-height:1.5;" {
                "Hi " (name) " (" strong { "@" (handle) } "),"
            }
            p style="margin:0 0 12px;color:#3f3f46;line-height:1.5;" {
                "Your Campfire account is ready. Jump into your team's open rooms to start chatting in real time, react with emoji boosts, or mention teammates with "
                code style="background:#f4f4f5;padding:2px 6px;border-radius:4px;font-size:13px;" { "@handle" }
                "."
            }
            p style="margin:20px 0 0;padding-top:12px;border-top:1px solid #e4e4e7;font-size:12px;color:#71717a;" {
                "Sent by Campfire (powered by Slabs)"
            }
        },
    );

    // Anyone with a join code can trigger this email, so it counts against the workspace's
    // daily budget. The mailer drops it and logs a warning when a cap is spent.
    ctx.mail
        .send_with_quota(
            Email {
                from: ctx.mail.default_from().to_string(),
                to: email,
                subject,
                text_body: format!(
                    "Hi {name} (@{handle}),\n\nWelcome to {} on Campfire (powered by Slabs)!",
                    payload.account_name
                ),
                html_body: Some(html_doc.into_string()),
            },
            Some(&mail_scope("welcome", &account_id)),
            false,
        )
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    #[tokio::test]
    async fn renders_html_and_plaintext_welcome_email() {
        let app = crate::test_app().await;

        let setup: Value = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Campfire HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await
            .json();
        let admin_user_id = setup["admin_user_id"].as_str().unwrap();

        app.run_job_now(
            "send_welcome_email",
            json!({
                "user_id": admin_user_id,
                "account_name": "Campfire HQ"
            }),
        )
        .await;

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, "alice@example.com");
        assert_eq!(emails[0].subject, "Welcome to Campfire HQ!");
        assert!(emails[0].text_body.contains("Hi Alice (@alice)"));

        let html = emails[0]
            .html_body
            .as_deref()
            .expect("html_body should be rendered via email_layout");
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("max-width:600px"));
        assert!(html.contains("Welcome to Campfire HQ!"));
        assert!(html.contains("@alice"));
    }
}
