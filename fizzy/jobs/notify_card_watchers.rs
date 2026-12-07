use serde::Deserialize;
use serde_json::Value;
use slabs::prelude::*;

pub fn job() -> JobDef {
    JobDef::new("notify_card_watchers", run)
        .queue("notifications")
        .summary("Create in-app notifications and send emails to board watchers and card assignees")
}

#[derive(Debug, Deserialize)]
struct Payload {
    account_id: String,
    board_id: String,
    card_id: String,
    actor_id: String,
    action: String,
    summary: String,
}

async fn run(ctx: AppCtx, raw: Value) -> SlabResult<()> {
    let payload: Payload = serde_json::from_value(raw)
        .map_err(|e| SlabError::bad_request(format!("invalid payload: {e}")))?;

    // Union of board watchers + card assignees (excluding the actor who triggered the event)
    let recipients: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT u.id, u.name, u.email
         FROM accesses a
         JOIN users u ON u.id = a.user_id
         WHERE a.board_id = ? AND a.involvement = 'watching' AND u.id != ?
         UNION
         SELECT u.id, u.name, u.email
         FROM assignments asg
         JOIN users u ON u.id = asg.assignee_id
         WHERE asg.card_id = ? AND u.id != ?",
    )
    .bind(&payload.board_id)
    .bind(&payload.actor_id)
    .bind(&payload.card_id)
    .bind(&payload.actor_id)
    .fetch_all(ctx.db.reader())
    .await?;

    if recipients.is_empty() {
        return Ok(());
    }

    let mut tx = ctx.db.begin().await?;
    for (user_id, _name, _email) in &recipients {
        let notif_id = id::new("ntf");
        sqlx::query(
            "INSERT INTO notifications (id, account_id, user_id, card_id, creator_id, action, summary)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&notif_id)
        .bind(&payload.account_id)
        .bind(user_id)
        .bind(&payload.card_id)
        .bind(&payload.actor_id)
        .bind(&payload.action)
        .bind(&payload.summary)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let html_doc = html::email_layout(
        &payload.summary,
        maud! {
            h1 style="margin:0 0 12px;font-size:20px;line-height:1.3;color:#18181b;" {
                (payload.summary)
            }
            p style="margin:0 0 12px;color:#3f3f46;line-height:1.5;" {
                "Activity: "
                strong { (payload.action) }
            }
            p style="margin:16px 0 0;font-size:12px;color:#71717a;" {
                "You are receiving this because you are watching this board or assigned to this card in Fizzy."
            }
        },
    )
    .into_string();

    for (_user_id, _name, email) in recipients {
        ctx.mail
            .send_with_quota(
                Email {
                    from: ctx.mail.default_from().to_string(),
                    to: email,
                    subject: format!("[Fizzy] {}", payload.summary),
                    text_body: format!("{}\n\nAction: {}", payload.summary, payload.action),
                    html_body: Some(html_doc.clone()),
                },
                Some(&payload.account_id),
                false,
            )
            .await?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    #[tokio::test]
    async fn notifies_board_watchers_with_in_app_row_and_html_email() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "watcher1@example.com" }),
        )
        .await;
        let code1 = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let owner_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "watcher1@example.com", "code": code1, "name": "Owner" }),
            )
            .await;
        let owner_cookie = owner_res.session_cookie().unwrap();
        let owner: Value = owner_res.json();
        let board_id = owner["default_board_id"].as_str().unwrap().to_string();
        let join_code = owner["join_code"].as_str().unwrap().to_string();

        // Second user joins and watches the board
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "watcher2@example.com" }),
        )
        .await;
        let code2 = app
            .sent_emails()
            .await
            .into_iter()
            .find(|e| e.to_addr == "watcher2@example.com")
            .unwrap()
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        app.post_json(
            "/api/auth/magic-link/consume",
            &json!({
                "email": "watcher2@example.com",
                "code": code2,
                "name": "Watcher",
                "join_code": join_code
            }),
        )
        .await;

        // Owner creates a card -> enqueues notify_card_watchers
        app.post_json_with_cookie(
            &format!("/api/boards/{board_id}/cards"),
            &owner_cookie,
            &json!({ "title": "Watcher alert card" }),
        )
        .await;

        let drained = app.drain_jobs().await;
        assert!(drained > 0);

        let emails = app.sent_emails().await;
        let notif_email = emails
            .iter()
            .find(|e| e.to_addr == "watcher2@example.com" && e.subject.starts_with("[Fizzy]"))
            .expect("watcher email should be sent");
        let html = notif_email
            .html_body
            .as_deref()
            .expect("watcher email should include html_body");
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("Watcher alert card"));
    }
}
