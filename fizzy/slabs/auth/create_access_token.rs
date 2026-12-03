use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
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
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let desc = input.description.trim();
    let mut v = Validate::new();
    v.required("description", desc)
        .max_len("description", desc, 120);
    v.finish()?;
    if !matches!(input.permission.as_str(), "read" | "write") {
        return Err(SlabError::validation("permission", "must be read or write"));
    }

    let issued = ctx
        .auth
        .issue_access_token(&principal.user_id, &principal.role, desc, &input.permission)
        .await?;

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
