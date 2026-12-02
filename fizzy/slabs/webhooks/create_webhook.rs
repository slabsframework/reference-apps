use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::{prelude::*, webhooks::WebhookRecord};

pub fn slab() -> SlabDef {
    SlabDef::post("/api/boards/{board_id}/webhooks", handle)
        .name("webhooks.create_webhook")
        .summary("Register a signed outbound webhook for board card events")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub name: String,
    pub url: String,
    pub subscribed_actions: Vec<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(board_id): Path<String>,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<WebhookRecord>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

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

    let hook = ctx
        .webhooks
        .register(
            &board_id,
            &input.name,
            &input.url,
            &input.subscribed_actions,
        )
        .await?;

    Ok((StatusCode::CREATED, Json(hook)))
}
