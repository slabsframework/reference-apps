use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use slabs::prelude::*;

pub fn job() -> JobDef {
    JobDef::new("record_book_activity", run)
        .queue("books")
        .summary("Refresh cached book activity summary in slabs-cache (book:{book_id}:summary)")
}

#[derive(Debug, Deserialize)]
struct Payload {
    book_id: String,
    #[serde(default)]
    leaf_id: Option<String>,
    action: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BookSummary {
    pub book_id: String,
    pub active_leaves: i64,
    pub total_edits: i64,
    pub last_leaf_id: Option<String>,
    pub last_action: String,
    pub updated_at: String,
}

async fn run(ctx: AppCtx, raw: Value) -> SlabResult<()> {
    let payload: Payload = serde_json::from_value(raw)
        .map_err(|e| SlabError::bad_request(format!("invalid payload: {e}")))?;

    let (active_leaves,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM leaves WHERE book_id = ? AND status = 'active'")
            .bind(&payload.book_id)
            .fetch_one(ctx.db.reader())
            .await?;

    let (total_edits,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*)
         FROM edits e
         JOIN leaves l ON l.id = e.leaf_id
         WHERE l.book_id = ?",
    )
    .bind(&payload.book_id)
    .fetch_one(ctx.db.reader())
    .await?;

    let summary = BookSummary {
        book_id: payload.book_id.clone(),
        active_leaves,
        total_edits,
        last_leaf_id: payload.leaf_id,
        last_action: payload.action,
        updated_at: Utc::now().to_rfc3339(),
    };

    ctx.cache
        .set_json(&format!("book:{}:summary", payload.book_id), &summary, 3600)
        .await?;

    Ok(())
}
