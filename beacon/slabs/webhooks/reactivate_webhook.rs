use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;
use slabs::webhooks::WebhookRecord;

use crate::discovered_slabs::_organizations::{load_current_organization, webhook_scope_for_org};
use crate::discovered_slabs::_webhooks::{
    webhook_reactivate_id, webhook_status, webhook_status_id,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/api/webhooks/{webhook_id}/reactivate", handle)
        .name("webhooks.reactivate_webhook")
        .summary(
            "Turn an outgoing webhook back on after repeated failed deliveries stopped it, and reset its failure count",
        )
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(webhook_id): Path<String>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can turn outgoing webhooks back on.",
        ));
    }
    // Each reactivation buys another run of failed attempts, so keep it rare.
    ctx.rate_limit
        .check_in("webhook_reactivate", &org.id, 10, 3600)?;

    let scope = webhook_scope_for_org(&org.id);
    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: current organization membership resolved before the query
    let hook: Option<WebhookRecord> = sqlx::query_as(
        "UPDATE slabs_webhooks
         SET active = 1, consecutive_failures = 0, disabled_at = NULL
         WHERE id = ? AND scope_id = ?
         RETURNING id, scope_id, name, url, signing_secret, subscribed_actions_json, active,
                   created_at, consecutive_failures, disabled_at",
    )
    .bind(&webhook_id)
    .bind(scope)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(hook) = hook else {
        return Err(SlabError::not_found("webhook not found"));
    };

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "webhook.reactivated",
            "webhook",
            &webhook_id,
            &json!({ "organization_id": org.id }),
        )
        .await?;
    tx.commit().await?;

    if htmx::is_htmx(&headers) {
        let markup = maud! {
            (htmx::oob_replace(&webhook_status_id(&hook.id), webhook_status(&hook)))
            (htmx::oob_delete(&webhook_reactivate_id(&hook.id)))
        };
        return Ok((StatusCode::OK, markup).into_response());
    }

    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };

    async fn stop_webhook(app: &slabs::test::TestApp, webhook_id: &str) {
        sqlx::query(
            "UPDATE slabs_webhooks
             SET active = 0, consecutive_failures = 50, disabled_at = '2026-01-01T00:00:00Z'
             WHERE id = ?",
        )
        .bind(webhook_id)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn only_admin_can_turn_a_stopped_webhook_back_on() {
        let app = crate::test_app().await;
        let hook = app
            .ctx
            .webhooks
            .register(
                "global",
                "Ops Hook",
                "https://hooks.example.com/ops",
                &["incident.created".to_string()],
            )
            .await
            .unwrap();
        stop_webhook(&app, &hook.id).await;
        let path = format!("/api/webhooks/{}/reactivate", hook.id);

        let member_cookie = app.acting_as("usr_member", "member").await;
        app.post_empty_with_cookie(&path, &member_cookie)
            .await
            .assert_forbidden();

        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        let htmx_req = Request::builder()
            .method(Method::POST)
            .uri(&path)
            .header(header::COOKIE, &admin_cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        app.request(htmx_req)
            .await
            .assert_ok()
            .assert_contains(&format!("outerHTML:#webhook-status-{}", hook.id))
            .assert_contains("Active")
            .assert_contains(&format!("id=\"webhook-reactivate-{}\"", hook.id))
            .assert_contains("hx-swap-oob=\"delete\"");

        let hooks = app.ctx.webhooks.list_for_scope("global").await.unwrap();
        let reloaded = hooks.iter().find(|h| h.id == hook.id).unwrap();
        assert!(reloaded.active);
        assert_eq!(reloaded.consecutive_failures, 0);
        assert!(reloaded.disabled_at.is_none());

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "webhook.reactivated" && a.target_id == hook.id));
    }

    #[tokio::test]
    async fn unknown_webhook_is_not_found() {
        let app = crate::test_app().await;
        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        app.post_empty_with_cookie("/api/webhooks/whk_missing/reactivate", &admin_cookie)
            .await
            .assert_not_found();
    }
}
