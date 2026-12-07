use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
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
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

    ctx.rate_limit
        .check_in("webhook_create_ip", &ip.to_string(), 20, 60)?;
    ctx.rate_limit
        .check_in("webhook_create_user", &principal.user_id, 20, 60)?;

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
    .fetch_optional(ctx.db.reader())
    .await?;

    let Some((creator_id,)) = board else {
        return Err(SlabError::forbidden("board not found or no access"));
    };

    if principal.role != "admin" && creator_id != principal.user_id {
        return Err(SlabError::forbidden(
            "only board creators or admins can register webhooks",
        ));
    }

    // The framework counts existing webhooks in the same transaction as the insert, so
    // concurrent requests cannot push a board past the cap. A full board returns 409.
    let options = RegisterWebhookOptions::new().max_per_scope(MAX_WEBHOOKS_PER_BOARD);
    let hook = ctx
        .webhooks
        .scoped(&board_id)
        .register_with_options(name, &input.url, &input.subscribed_actions, &options)
        .await
        .map_err(|err| {
            if err.status_code() == StatusCode::CONFLICT {
                SlabError::conflict(format!(
                    "This board already has {MAX_WEBHOOKS_PER_BOARD} webhooks. Delete one before adding another."
                ))
            } else {
                err
            }
        })?;

    let mut tx = ctx.db.begin().await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&principal.user_id),
            "webhook.created",
            "webhook",
            &hook.id,
            &json!({
                "board_id": board_id,
                "name": hook.name,
                "url": hook.url,
                "subscribed_actions": input.subscribed_actions,
            }),
        )
        .await?;
    tx.commit().await?;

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

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn registers_webhook_and_enforces_validation_and_creator_or_admin_guard() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_json(
                "/api/boards/brd_x/webhooks",
                &json!({
                    "name": "Anon",
                    "url": "https://hooks.example.com/fizzy",
                    "subscribed_actions": ["card_published"]
                }),
            )
            .await
            .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "whadmin@example.com" }),
        )
        .await;
        let admin_code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let admin_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "whadmin@example.com", "code": admin_code, "name": "Admin" }),
            )
            .await;
        let admin_cookie = admin_res.session_cookie().unwrap();
        let admin: Value = admin_res.json();
        let board_id = admin["default_board_id"].as_str().unwrap();
        let join_code = admin["join_code"].as_str().unwrap().to_string();

        let no_actions = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/webhooks"),
                &admin_cookie,
                &json!({
                    "name": "Empty",
                    "url": "https://hooks.example.com/fizzy",
                    "subscribed_actions": []
                }),
            )
            .await;
        assert_eq!(no_actions.status, StatusCode::UNPROCESSABLE_ENTITY);

        let created = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/webhooks"),
                &admin_cookie,
                &json!({
                    "name": "CI Hook",
                    "url": "https://hooks.example.com/fizzy",
                    "subscribed_actions": ["card_published", "card_closed"]
                }),
            )
            .await;
        assert_eq!(created.status, StatusCode::CREATED);
        let body: Value = created.json();
        let hook_id = body["id"].as_str().unwrap();
        assert_eq!(body["active"], true);
        assert!(!body["signing_secret"].as_str().unwrap().is_empty());
        assert_eq!(body["events"], json!(["card_published", "card_closed"]));

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "webhook.created" && a.target_id == hook_id));

        // Regular member who is not the board creator must be forbidden from registering webhooks
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "whmember@example.com" }),
        )
        .await;
        let member_code = app
            .sent_emails()
            .await
            .into_iter()
            .find(|e| e.to_addr == "whmember@example.com")
            .unwrap()
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let member_cookie = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({
                    "email": "whmember@example.com",
                    "code": member_code,
                    "join_code": join_code
                }),
            )
            .await
            .session_cookie()
            .unwrap();

        let forbidden = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/webhooks"),
                &member_cookie,
                &json!({
                    "name": "Rogue Hook",
                    "url": "https://hooks.example.com/rogue",
                    "subscribed_actions": ["card_published"]
                }),
            )
            .await;
        assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn rejects_registration_when_board_is_full() {
        let app = crate::test_app().await;
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "whfull@example.com" }),
        )
        .await;
        let code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "whfull@example.com", "code": code, "name": "Admin" }),
            )
            .await;
        let cookie = res.session_cookie().unwrap();
        let body: Value = res.json();
        let board_id = body["default_board_id"].as_str().unwrap();

        let actions = vec!["card_published".to_string()];
        let options = slabs::prelude::RegisterWebhookOptions::new()
            .max_per_scope(super::MAX_WEBHOOKS_PER_BOARD);
        for i in 0..super::MAX_WEBHOOKS_PER_BOARD {
            app.ctx
                .webhooks
                .scoped(board_id)
                .register_with_options(
                    &format!("Hook {i}"),
                    "https://hooks.example.com/fizzy",
                    &actions,
                    &options,
                )
                .await
                .unwrap();
        }

        let full = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/webhooks"),
                &cookie,
                &json!({
                    "name": "One too many",
                    "url": "https://hooks.example.com/fizzy",
                    "subscribed_actions": ["card_closed"]
                }),
            )
            .await;
        assert_eq!(full.status, StatusCode::CONFLICT);
        assert!(full.text().contains("This board already has 20 webhooks."));
    }
}
