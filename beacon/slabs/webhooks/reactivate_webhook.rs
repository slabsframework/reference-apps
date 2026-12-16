use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_webhooks::{
    webhook_reactivate_id, webhook_status, webhook_status_id,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/webhooks/{webhook_id}/reactivate", handle)
        .name("webhooks.reactivate_webhook")
        .summary("Turn a stopped outgoing webhook back on")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(webhook_id): Path<String>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let reactivated = ctx
        .webhooks
        .reactivate(
            crate::discovered_slabs::_webhooks::WEBHOOK_SCOPE,
            &webhook_id,
        )
        .await?;
    if !reactivated {
        return Err(SlabError::not_found("Webhook not found."));
    }

    let mut tx = ctx.db.begin().await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "webhook.reactivated",
            "webhook",
            &webhook_id,
            &json!({}),
        )
        .await?;
    tx.commit().await?;

    if htmx::is_htmx(&headers) {
        let updated = ctx
            .webhooks
            .list_for_scope(crate::discovered_slabs::_webhooks::WEBHOOK_SCOPE)
            .await?
            .into_iter()
            .find(|h| h.id == webhook_id);
        let status_oob = match updated {
            Some(ref hook) => maud! {
                span id=(webhook_status_id(&webhook_id)) hx-swap-oob="outerHTML" {
                    (webhook_status(hook))
                }
            },
            None => maud! {},
        };
        let body = maud! {
            (status_oob)
            (htmx::oob_delete(&webhook_reactivate_id(&webhook_id)))
        };
        return Ok((StatusCode::OK, body).into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success("Webhook turned back on."),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn reactivates_stopped_webhook() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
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

        app.post_plain_form_with_cookie(
            &format!("/settings/webhooks/{}/reactivate", hook.id),
            &cookie,
            "",
        )
        .await
        .assert_redirect("/settings");
    }
}
