use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::{prelude::*, webhooks::WebhookDelivery};

pub fn slab() -> SlabDef {
    SlabDef::get(
        "/api/boards/{board_id}/webhooks/{webhook_id}/deliveries",
        handle,
    )
    .name("webhooks.list_deliveries")
    .summary("List HMAC-signed delivery attempts for a board webhook")
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub deliveries: Vec<WebhookDelivery>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path((board_id, webhook_id)): Path<(String, String)>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;

    let allowed: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM boards b
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = ?
         WHERE b.id = ? AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&board_id)
    .fetch_optional(ctx.db.pool())
    .await?;

    if allowed.is_none() {
        return Err(SlabError::forbidden("board not found or no access"));
    }

    let deliveries = ctx.webhooks.list_deliveries(&webhook_id, 50).await?;
    Ok(Json(Output { deliveries }))
}
