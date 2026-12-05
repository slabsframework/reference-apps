use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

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
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    SlabJson(input): SlabJson<CreateTokenInput>,
) -> SlabResult<(StatusCode, Json<CreatedTokenResponse>)> {
    let session = ctx.auth.require_session(&jar).await?;

    let description = input.description.trim();
    let mut v = Validate::new();
    v.required("description", description);
    v.max_len("description", description, 120);
    v.one_of("permission", &input.permission, &["read", "write"]);
    v.finish()?;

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
}
