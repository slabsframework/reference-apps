use axum::{
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::delete("/settings/webhooks/{webhook_id}", handle)
        .name("webhooks.delete_webhook")
        .summary("Delete a registered outgoing webhook")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    uri: Uri,
    Path(webhook_id): Path<String>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    if let Err(err) = html::verify_action_token_header(
        &ctx.auth,
        &session.id,
        &Method::DELETE,
        uri.path(),
        &headers,
    ) {
        if htmx::is_htmx(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::settings::show_settings(),
                &Flash::warning("This page expired, so nothing was deleted. Try again."),
            ));
        }
        return Err(err);
    }

    let deleted = ctx
        .webhooks
        .delete(
            crate::discovered_slabs::_webhooks::WEBHOOK_SCOPE,
            &webhook_id,
        )
        .await?;
    if !deleted {
        return Err(SlabError::not_found("Webhook not found."));
    }

    let mut tx = ctx.db.begin().await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "webhook.deleted",
            "webhook",
            &webhook_id,
            &json!({}),
        )
        .await?;
    tx.commit().await?;

    if htmx::is_htmx(&headers) {
        return Ok((
            StatusCode::OK,
            htmx::oob_delete(&format!("webhook-row-{webhook_id}")),
        )
            .into_response());
    }

    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Method, Request},
    };
    use slabs::prelude::html;

    #[tokio::test]
    async fn deletes_webhook_with_action_token() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let (session_id,): (String,) =
            sqlx::query_as("SELECT id FROM slabs_sessions WHERE user_id = 'usr_1' LIMIT 1")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();

        let hook = app
            .ctx
            .webhooks
            .register(
                crate::discovered_slabs::_webhooks::WEBHOOK_SCOPE,
                "Ops",
                "https://hooks.example.com/ops",
                &["incident.created".to_string()],
            )
            .await
            .unwrap();
        let path = format!("/settings/webhooks/{}", hook.id);
        let token = html::action_token(&app.ctx.auth, &session_id, &Method::DELETE, &path);
        let req = Request::builder()
            .method(Method::DELETE)
            .uri(&path)
            .header("cookie", &cookie)
            .header(html::ACTION_TOKEN_HEADER, token)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        app.request(req).await.assert_ok();
    }
}
