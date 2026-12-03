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
    .summary("List HMAC-signed delivery attempts scoped to a board webhook")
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
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&board_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    if allowed.is_none() {
        return Err(SlabError::forbidden("board not found or no access"));
    }

    let deliveries = ctx
        .webhooks
        .list_deliveries_for_scope(&board_id, &webhook_id, 50)
        .await?;
    Ok(Json(Output { deliveries }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn blocks_cross_board_webhook_delivery_idor() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "owner@example.com" }),
        )
        .await;
        let code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let auth_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "owner@example.com", "code": code, "name": "Owner" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let user: Value = auth_res.json();
        let board_a = user["default_board_id"].as_str().unwrap().to_string();

        // Create second board B
        let board_b_res = app
            .post_json_with_cookie(
                "/api/boards",
                &cookie,
                &json!({ "name": "Board B", "all_access": true }),
            )
            .await;
        assert_eq!(board_b_res.status, StatusCode::CREATED);
        let board_b: Value = board_b_res.json();
        let board_b_id = board_b["id"].as_str().unwrap();

        // Register webhook on board A
        let wh_res = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_a}/webhooks"),
                &cookie,
                &json!({
                    "name": "Board A Hook",
                    "url": "https://hooks.example.com/a",
                    "subscribed_actions": ["card_published"]
                }),
            )
            .await;
        assert_eq!(wh_res.status, StatusCode::CREATED);
        let wh: Value = wh_res.json();
        let webhook_a_id = wh["id"].as_str().unwrap();

        // Fetching deliveries via Board A succeeds
        let own_res = app
            .get_with_cookie(
                &format!("/api/boards/{board_a}/webhooks/{webhook_a_id}/deliveries"),
                &cookie,
            )
            .await;
        assert_eq!(own_res.status, StatusCode::OK);

        // Fetching Board A's webhook deliveries via Board B MUST return 404 Not Found
        let idor_res = app
            .get_with_cookie(
                &format!("/api/boards/{board_b_id}/webhooks/{webhook_a_id}/deliveries"),
                &cookie,
            )
            .await;
        assert_eq!(idor_res.status, StatusCode::NOT_FOUND);
    }
}
