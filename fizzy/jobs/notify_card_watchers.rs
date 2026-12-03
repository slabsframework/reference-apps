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
    .fetch_all(ctx.db.pool())
    .await?;

    let from = std::env::var("SLABS_MAIL_FROM")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| ctx.mail.default_from().to_string());

    for (user_id, _name, email) in recipients {
        let notif_id = id::new("ntf");
        sqlx::query(
            "INSERT INTO notifications (id, account_id, user_id, card_id, creator_id, action, summary)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&notif_id)
        .bind(&payload.account_id)
        .bind(&user_id)
        .bind(&payload.card_id)
        .bind(&payload.actor_id)
        .bind(&payload.action)
        .bind(&payload.summary)
        .execute(ctx.db.pool())
        .await?;

        ctx.mail
            .send(Email {
                from: from.clone(),
                to: email,
                subject: format!("[Fizzy] {}", payload.summary),
                text_body: format!("{}\n\nAction: {}", payload.summary, payload.action),
                html_body: None,
            })
            .await?;
    }

    Ok(())
}
