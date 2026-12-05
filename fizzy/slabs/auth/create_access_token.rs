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
    SlabDef::post("/api/my/access-tokens", handle)
        .name("auth.create_access_token")
        .summary("Create a Personal Access Token (Bearer) for CLI tools and AI agents")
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
    let mut v = Validate::new();
    v.required("description", desc)
        .max_len("description", desc, 120)
        .one_of("permission", &input.permission, &["read", "write"]);
    v.finish()?;

    let issued = ctx
        .auth
        .issue_access_token(&principal.user_id, &principal.role, desc, &input.permission)
        .await?;

    let mut tx = ctx.db.begin().await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&principal.user_id),
            "access_token.created",
            "access_token",
            &issued.id,
            &json!({
                "description": issued.description,
                "permission": issued.permission,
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
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn issues_access_token_and_enforces_auth_validation_and_write_scope() {
        let app = crate::test_app().await;

        let unauth = app
            .post_json(
                "/api/my/access-tokens",
                &json!({ "description": "cli", "permission": "write" }),
            )
            .await;
        assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "pat@example.com" }),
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
                &json!({ "email": "pat@example.com", "code": code, "name": "Pat" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();

        let bad_perm = app
            .post_json_with_cookie(
                "/api/my/access-tokens",
                &cookie,
                &json!({ "description": "cli", "permission": "admin" }),
            )
            .await;
        assert_eq!(bad_perm.status, StatusCode::UNPROCESSABLE_ENTITY);

        let read_pat_res = app
            .post_json_with_cookie(
                "/api/my/access-tokens",
                &cookie,
                &json!({ "description": "readonly-ci", "permission": "read" }),
            )
            .await;
        assert_eq!(read_pat_res.status, StatusCode::CREATED);
        let read_pat: Value = read_pat_res.json();
        let token = read_pat["token"].as_str().unwrap();
        let token_id = read_pat["id"].as_str().unwrap();
        assert_eq!(read_pat["permission"], "read");
        assert!(!token.is_empty());

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "access_token.created" && a.target_id == token_id));

        // Read-only Bearer token can read boards but cannot mint another token
        assert_eq!(
            app.get_with_bearer("/api/boards", token).await.status,
            StatusCode::OK
        );
        let write_attempt = app
            .post_json_with_bearer(
                "/api/my/access-tokens",
                token,
                &json!({ "description": "nested", "permission": "write" }),
            )
            .await;
        assert_eq!(write_attempt.status, StatusCode::FORBIDDEN);
    }
}
