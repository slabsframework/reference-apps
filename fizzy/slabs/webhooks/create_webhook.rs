use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

const MAX_WEBHOOKS_PER_BOARD: i64 = 20;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/boards/{board_id}/webhooks", handle)
        .name("webhooks.create_webhook")
        .summary("Register a signed outbound webhook for board card events (board creator or admin only)")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub name: String,
    pub url: String,
    pub subscribed_actions: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub scope_id: String,
    pub name: String,
    pub url: String,
    pub events: Vec<String>,
    pub signing_secret: String,
    pub active: bool,
    pub created_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    headers: HeaderMap,
    Path(board_id): Path<String>,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

    ctx.rate_limit.check_pair(
        &format!("webhook_create:ip:{ip}"),
        20,
        &format!("webhook_create:user:{}", principal.user_id),
        20,
        60,
    )?;

    let name = input.name.trim();
    let mut v = Validate::new();
    v.required("name", name).max_len("name", name, 120);
    v.finish()?;
    if input.subscribed_actions.is_empty() || input.subscribed_actions.len() > 20 {
        return Err(SlabError::validation(
            "subscribed_actions",
            "must subscribe to between 1 and 20 actions",
        ));
    }

    let board: Option<(String,)> = sqlx::query_as(
        "SELECT b.creator_id FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&board_id)
    .fetch_optional(ctx.db.pool())
    .await?;

    let Some((creator_id,)) = board else {
        return Err(SlabError::forbidden("board not found or no access"));
    };

    if principal.role != "admin" && creator_id != principal.user_id {
        return Err(SlabError::forbidden(
            "only board creators or admins can register webhooks",
        ));
    }

    let (existing_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM slabs_webhooks WHERE scope_id = ?")
            .bind(&board_id)
            .fetch_one(ctx.db.pool())
            .await?;

    if existing_count >= MAX_WEBHOOKS_PER_BOARD {
        return Err(SlabError::validation(
            "board_id",
            "maximum of 20 webhooks per board reached",
        ));
    }

    let hook = ctx
        .webhooks
        .register(&board_id, name, &input.url, &input.subscribed_actions)
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(Output {
            id: hook.id,
            scope_id: hook.scope_id,
            name: hook.name,
            url: hook.url,
            events: input.subscribed_actions,
            signing_secret: hook.signing_secret,
            active: hook.active,
            created_at: hook.created_at,
        }),
    ))
}
