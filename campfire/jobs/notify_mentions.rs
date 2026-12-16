use serde::Deserialize;
use serde_json::{json, Value};
use slabs::prelude::*;

use crate::discovered_slabs::_limits::mail_scope;
use std::collections::HashSet;

pub fn job() -> JobDef {
    JobDef::new("notify_mentions", run)
        .queue("notifications")
        .summary("Extract @handle mentions from a message and notify mentioned room members via email and realtime")
}

#[derive(Debug, Deserialize)]
struct Payload {
    message_id: String,
    room_id: String,
    author_id: String,
    author_name: String,
    body: String,
}

async fn run(ctx: AppCtx, raw: Value) -> SlabResult<()> {
    let payload: Payload = serde_json::from_value(raw)
        .map_err(|e| SlabError::bad_request(format!("invalid payload: {e}")))?;

    let handles = extract_handles(&payload.body);
    if handles.is_empty() {
        return Ok(());
    }

    let room: Option<(String, String)> =
        sqlx::query_as("SELECT name, account_id FROM rooms WHERE id = ?")
            .bind(&payload.room_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    let Some((room_name, account_id)) = room else {
        return Ok(());
    };
    let mail_scope = mail_scope("mention", &account_id);

    for handle in handles {
        let recipient: Option<(String, String, String)> = sqlx::query_as(
            "SELECT u.id, u.name, u.email
             FROM users u
             JOIN memberships m ON m.user_id = u.id
             WHERE u.handle = ?
               AND u.account_id = ?
               AND m.room_id = ?
               AND u.id != ?
               AND m.involvement != 'nothing'",
        )
        .bind(&handle)
        .bind(&account_id)
        .bind(&payload.room_id)
        .bind(&payload.author_id)
        .fetch_optional(ctx.db.reader())
        .await?;

        let Some((recipient_id, recipient_name, recipient_email)) = recipient else {
            continue;
        };

        let subject = format!("{} mentioned you in #{}", payload.author_name, room_name);
        let html_doc = html::email_layout(
            &subject,
            maud! {
                h1 style="margin:0 0 12px;font-size:20px;line-height:1.3;color:#18181b;" {
                    (payload.author_name) " mentioned you in #" (room_name)
                }
                p style="margin:0 0 12px;color:#3f3f46;line-height:1.5;" {
                    "Hi " (recipient_name) ","
                }
                blockquote style="margin:0 0 16px;padding:12px 16px;border-left:3px solid #18181b;background:#f4f4f5;border-radius:4px;color:#27272a;line-height:1.5;" {
                    (payload.body)
                }
                p style="margin:20px 0 0;padding-top:12px;border-top:1px solid #e4e4e7;font-size:12px;color:#71717a;" {
                    "You received this notification because your involvement in #" (room_name) " includes mentions."
                }
            },
        );

        // Any member can trigger these emails, so they count against the workspace's daily
        // budget. The mailer drops one and logs a warning when a cap is spent; the realtime
        // notification below still goes out.
        ctx.mail
            .send_with_quota(
                Email {
                    from: ctx.mail.default_from().to_string(),
                    to: recipient_email,
                    subject,
                    text_body: format!(
                        "Hi {recipient_name},\n\n{} wrote in #{room_name}:\n\n> {}\n",
                        payload.author_name, payload.body
                    ),
                    html_body: Some(html_doc.into_string()),
                },
                Some(&mail_scope),
                false,
            )
            .await?;

        ctx.realtime.publish_json(
            &format!("user:{recipient_id}"),
            "mention",
            &json!({
                "message_id": payload.message_id,
                "room_id": payload.room_id,
                "room_name": room_name,
                "author_name": payload.author_name,
                "body": payload.body,
            }),
        );
    }

    Ok(())
}

fn extract_handles(body: &str) -> HashSet<String> {
    let mut handles = HashSet::new();
    let mut chars = body.char_indices().peekable();
    let mut prev: Option<char> = None;

    while let Some((_idx, ch)) = chars.next() {
        let valid_boundary =
            prev.is_none_or(|p| !(p.is_ascii_alphanumeric() || p == '_' || p == '.'));
        if ch == '@' && valid_boundary {
            let mut clean = String::new();
            while let Some(&(_, next_ch)) = chars.peek() {
                if next_ch.is_ascii_alphanumeric() || next_ch == '_' {
                    clean.push(next_ch.to_ascii_lowercase());
                    prev = Some(next_ch);
                    chars.next();
                } else {
                    break;
                }
            }
            if !clean.is_empty() {
                handles.insert(clean);
            }
        } else {
            prev = Some(ch);
        }
    }
    handles
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    #[tokio::test]
    async fn renders_html_and_plaintext_mention_email() {
        let app = crate::test_app().await;

        let setup: Value = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Mentions HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await
            .json();
        let admin_id = setup["admin_user_id"].as_str().unwrap();
        let room_id = setup["general_room_id"].as_str().unwrap();
        let join_code = setup["join_code"].as_str().unwrap();

        app.post_json(
            "/api/auth/sign-up",
            &json!({
                "join_code": join_code,
                "name": "Bob",
                "handle": "bob",
                "email": "bob@example.com",
                "password": "password123"
            }),
        )
        .await;

        app.run_job_now(
            "notify_mentions",
            json!({
                "message_id": "msg_test_1",
                "room_id": room_id,
                "author_id": admin_id,
                "author_name": "Alice",
                "body": "Hey @bob please check <script>deploy</script>"
            }),
        )
        .await;

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, "bob@example.com");
        assert_eq!(emails[0].subject, "Alice mentioned you in #General");
        assert!(emails[0].text_body.contains("Hi Bob"));

        let html = emails[0]
            .html_body
            .as_deref()
            .expect("html_body should be rendered via email_layout");
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("max-width:600px"));
        assert!(html.contains("Alice mentioned you in #General"));
        assert!(html.contains("&lt;script&gt;deploy&lt;/script&gt;"));
    }

    #[tokio::test]
    async fn workspace_daily_mail_cap_drops_mention_emails_but_still_notifies() {
        let app =
            crate::test_app_with_config(|config| config.with_mail_max_per_scope_day(Some(1))).await;

        let setup: Value = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Quota HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await
            .json();
        let admin_id = setup["admin_user_id"].as_str().unwrap();
        let room_id = setup["general_room_id"].as_str().unwrap();
        let join_code = setup["join_code"].as_str().unwrap();

        app.post_json(
            "/api/auth/sign-up",
            &json!({
                "join_code": join_code,
                "name": "Bob",
                "handle": "bob",
                "email": "bob@example.com",
                "password": "password123"
            }),
        )
        .await;

        for n in 0..3 {
            app.run_job_now(
                "notify_mentions",
                json!({
                    "message_id": format!("msg_quota_{n}"),
                    "room_id": room_id,
                    "author_id": admin_id,
                    "author_name": "Alice",
                    "body": "ping @bob"
                }),
            )
            .await;
        }

        assert_eq!(app.sent_emails().await.len(), 1);
    }

    #[test]
    fn extract_handles_supports_punctuation_and_ignores_emails() {
        let handles = super::extract_handles(
            "Hey (@Alice), \"@bob_2\" and cc:@Carol! Email dev@example.com or a.b@corp.io.",
        );
        assert!(handles.contains("alice"));
        assert!(handles.contains("bob_2"));
        assert!(handles.contains("carol"));
        assert!(!handles.contains("example"));
        assert!(!handles.contains("corp"));
        assert_eq!(handles.len(), 3);
    }
}
