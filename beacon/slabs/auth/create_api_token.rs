use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::MAX_PERSONAL_ACCESS_TOKENS;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/tokens", handle)
        .name("auth.create_api_token")
        .summary("Issue a personal Bearer API access token")
}

#[derive(Debug, Deserialize)]
struct CreateTokenInput {
    description: String,
    permission: String,
    #[serde(default)]
    ttl_days: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CreatedTokenResponse {
    id: String,
    token: String,
    permission: String,
    description: String,
    active_token_count: i64,
    max_tokens: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    SlabJson(input): SlabJson<CreateTokenInput>,
) -> SlabResult<(StatusCode, Json<CreatedTokenResponse>)> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check(&format!("api_token:{}", session.user_id), 20, 300)?;

    let description = input.description.trim();
    let mut v = Validate::new();
    v.required("description", description);
    v.max_len("description", description, 120);
    v.one_of("permission", &input.permission, &["read", "write"]);
    v.finish()?;

    let now = ctx.clock.now_rfc3339();
    let (active_tokens,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM slabs_access_tokens \
         WHERE user_id = ? AND (expires_at IS NULL OR expires_at > ?)",
    )
    .bind(&session.user_id)
    .bind(&now)
    .fetch_one(ctx.db.reader())
    .await?;
    if active_tokens >= MAX_PERSONAL_ACCESS_TOKENS {
        return Err(SlabError::conflict(
            "You can create up to 3 personal access tokens.",
        ));
    }

    let issued = ctx
        .auth
        .issue_access_token_with_expiry(
            &session.user_id,
            &session.role,
            description,
            &input.permission,
            input.ttl_days,
        )
        .await?;

    let mut tx = ctx.db.begin().await?;
    let (active_after,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM slabs_access_tokens \
         WHERE user_id = ? AND (expires_at IS NULL OR expires_at > ?)",
    )
    .bind(&session.user_id)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await?;
    if active_after > MAX_PERSONAL_ACCESS_TOKENS {
        sqlx::query("DELETE FROM slabs_access_tokens WHERE id = ? AND user_id = ?")
            .bind(&issued.id)
            .bind(&session.user_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Err(SlabError::conflict(
            "You can create up to 3 personal access tokens.",
        ));
    }

    let _audit_id = ctx
        .audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "user.token_created",
            "access_token",
            &issued.id,
            &json!({
                "permission": issued.permission,
                "description": issued.description,
                "ttl_days": input.ttl_days,
            }),
        )
        .await?;
    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(CreatedTokenResponse {
            id: issued.id,
            token: issued.token,
            permission: issued.permission,
            description: issued.description,
            active_token_count: active_after,
            max_tokens: MAX_PERSONAL_ACCESS_TOKENS,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn issues_prefixed_tokens_for_authenticated_sessions_only() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/tokens",
            &json!({ "description": "Unauth", "permission": "read" }),
        )
        .await
        .assert_unauthorized();

        let cookie = app.acting_as("usr_api", "admin").await;

        let write_res = app
            .post_json_with_cookie(
                "/api/tokens",
                &cookie,
                &json!({
                    "description": "CI deployer",
                    "permission": "write",
                    "ttl_days": 30
                }),
            )
            .await;
        write_res.assert_created();
        let write_body: CreatedTokenResponse = write_res.json();
        assert!(write_body.token.starts_with("slb_"));
        assert_eq!(write_body.permission, "write");
        assert_eq!(write_body.description, "CI deployer");

        let read_res = app
            .post_json_with_cookie(
                "/api/tokens",
                &cookie,
                &json!({
                    "description": "Status scraper",
                    "permission": "read"
                }),
            )
            .await;
        read_res.assert_created();
        let read_body: CreatedTokenResponse = read_res.json();
        assert!(read_body.token.starts_with("slb_"));
        assert_eq!(read_body.permission, "read");

        let entries = app.audit_entries(10).await;
        let created_events: Vec<_> = entries
            .iter()
            .filter(|e| e.action == "user.token_created")
            .collect();
        assert_eq!(created_events.len(), 2);
    }

    #[tokio::test]
    async fn limits_each_user_to_three_active_personal_access_tokens() {
        let app = crate::test_app().await;
        let member_cookie = app.acting_as("usr_member", "member").await;
        let admin_cookie = app.acting_as("usr_admin", "admin").await;

        for idx in 1..=3 {
            let res = app
                .post_json_with_cookie(
                    "/api/tokens",
                    &member_cookie,
                    &json!({
                        "description": format!("Token {idx}"),
                        "permission": "read",
                        "ttl_days": 1
                    }),
                )
                .await;
            res.assert_created();
            let body: CreatedTokenResponse = res.json();
            assert_eq!(body.active_token_count, idx);
            assert_eq!(body.max_tokens, 3);
        }

        // Fourth active token is rejected with 409 Conflict
        app.post_json_with_cookie(
            "/api/tokens",
            &member_cookie,
            &json!({
                "description": "Token 4",
                "permission": "read"
            }),
        )
        .await
        .assert_status(StatusCode::CONFLICT);

        // Another user still has their own independent 3-token quota
        app.post_json_with_cookie(
            "/api/tokens",
            &admin_cookie,
            &json!({
                "description": "Admin token 1",
                "permission": "write"
            }),
        )
        .await
        .assert_created();

        // Once the member's tokens expire, they can issue new ones again
        app.advance_time(std::time::Duration::from_secs(25 * 3600));
        let renewed = app
            .post_json_with_cookie(
                "/api/tokens",
                &member_cookie,
                &json!({
                    "description": "Renewed token",
                    "permission": "read"
                }),
            )
            .await;
        renewed.assert_created();
        let body: CreatedTokenResponse = renewed.json();
        assert_eq!(body.active_token_count, 1);
    }
}
