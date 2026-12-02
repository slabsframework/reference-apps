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
        "SELECT DISTINCT u.id, u.name, u.email
         FROM users u
         WHERE u.id != ?
           AND (
             EXISTS (
               SELECT 1 FROM accesses a
               WHERE a.board_id = ? AND a.user_id = u.id AND a.involvement = 'watching'
             )
             OR EXISTS (
               SELECT 1 FROM assignments asg
               WHERE asg.card_id = ? AND asg.assignee_id = u.id
             )
           )",
    )
    .bind(&payload.actor_id)
    .bind(&payload.board_id)
    .bind(&payload.card_id)
    .fetch_all(ctx.db.pool())
    .await?;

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
                from: ctx.mail.default_from().to_string(),
                to: email,
                subject: format!("[Fizzy] {}", payload.summary),
                text_body: format!("{}\n\nAction: {}", payload.summary, payload.action),
                html_body: None,
            })
            .await?;
    }

    Ok(())
}
