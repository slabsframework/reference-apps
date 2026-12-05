use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/tokens", handle)
        .name("auth.create_api_token")
        .summary("Issue a Personal Access Token (Bearer) for API clients, CLIs, and AI agents")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub description: String,
    #[serde(default = "default_permission")]
    pub permission: String,
}

fn default_permission() -> String {
    "write".to_string()
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub description: String,
    pub permission: String,
    pub token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let desc = input.description.trim();
    if desc.is_empty() {
        return Err(SlabError::validation("description", "cannot be empty"));
    }
    if !matches!(input.permission.as_str(), "read" | "write") {
        return Err(SlabError::validation("permission", "must be read or write"));
    }

    let issued = ctx
        .auth
        .issue_access_token(&principal.user_id, &principal.role, desc, &input.permission)
        .await?;

    let mut tx = ctx.db.begin().await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&principal.user_id),
            "user.token_created",
            "access_token",
            &issued.id,
            &json!({
                "permission": issued.permission,
                "description": issued.description,
            }),
        )
        .await?;
    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(Output {
            id: issued.id,
            description: issued.description,
            permission: issued.permission,
            token: issued.token,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::{json, Value};

    #[tokio::test]
    async fn issues_bearer_token_and_enforces_auth_and_validation() {
        let app = crate::test_app().await;

        let unauth = app
            .post_json("/api/tokens", &json!({ "description": "CLI" }))
            .await;
        assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Token Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let bad_perm = app
            .post_json_with_cookie(
                "/api/tokens",
                &cookie,
                &json!({ "description": "Bad", "permission": "admin" }),
            )
            .await;
        assert_eq!(bad_perm.status, StatusCode::UNPROCESSABLE_ENTITY);

        let res = app
            .post_json_with_cookie(
                "/api/tokens",
                &cookie,
                &json!({ "description": "Read CLI", "permission": "read" }),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED);
        let body: Value = res.json();
        assert_eq!(body["permission"], "read");
        let token_id = body["id"].as_str().unwrap();
        let token = body["token"].as_str().unwrap();

        let audit_entries = app
            .ctx
            .audit
            .list_for_target("access_token", token_id, 10)
            .await
            .unwrap();
        assert_eq!(audit_entries.len(), 1);
        assert_eq!(audit_entries[0].action, "user.token_created");

        // Read-only Bearer token cannot call write-authenticated endpoint -> 403
        let write_req = Request::builder()
            .method(Method::POST)
            .uri("/api/tokens")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"description":"Nested"}"#))
            .unwrap();
        assert_eq!(app.request(write_req).await.status, StatusCode::FORBIDDEN);
    }
}
