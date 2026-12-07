//! Action tokens for the `hx-delete` buttons. HTMX sends `DELETE` parameters in the query
//! string, so the token travels in a request header instead, keeping it out of access logs.

use axum::http::{HeaderMap, Method};
use slabs::prelude::*;

/// Header that carries the action token. The framework's CORS allowlist already names it.
pub const ACTION_TOKEN_HEADER: &str = "x-csrf-token";

/// Action token for a `DELETE` request to `path` in the session `session_id`.
pub fn delete_token(ctx: &AppCtx, session_id: &str, path: &str) -> String {
    html::action_token(&ctx.auth, session_id, &Method::DELETE, path)
}

/// The `hx-headers` value for a button that sends `DELETE` to `path`.
pub fn delete_token_headers(ctx: &AppCtx, session_id: &str, path: &str) -> String {
    let token = delete_token(ctx, session_id, path);
    serde_json::json!({ "X-CSRF-Token": token }).to_string()
}

/// Check the action token a `DELETE` request to `path` carries in [`ACTION_TOKEN_HEADER`].
pub fn verify_delete_token(
    ctx: &AppCtx,
    session_id: &str,
    path: &str,
    headers: &HeaderMap,
) -> SlabResult<()> {
    let token = headers
        .get(ACTION_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    html::verify_action_token(&ctx.auth, session_id, &Method::DELETE, path, token)
}
