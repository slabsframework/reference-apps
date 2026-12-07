use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{load_current_organization, webhook_scope_for_org};

pub fn slab() -> SlabDef {
    SlabDef::post("/api/webhooks", handle)
        .name("webhooks.register_webhook")
        .summary("Register an outgoing HMAC-signed webhook subscription")
}

#[derive(Debug, Deserialize)]
pub struct RegisterWebhookInput {
    pub name: String,
    pub url: String,
    pub subscribed_actions: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct RegisterWebhookOutput {
    pub id: String,
    pub name: String,
    pub url: String,
    pub signing_secret: String,
    pub subscribed_actions: Vec<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    SlabJson(input): SlabJson<RegisterWebhookInput>,
) -> SlabResult<(StatusCode, Json<RegisterWebhookOutput>)> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can register outgoing webhooks.",
        ));
    }

    let record = ctx
        .webhooks
        .register(
            webhook_scope_for_org(&org.id),
            &input.name,
            &input.url,
            &input.subscribed_actions,
        )
        .await?;

    let mut tx = ctx.db.begin().await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "webhook.registered",
            "webhook",
            &record.id,
            &json!({
                "name": record.name,
                "url": record.url,
                "subscribed_actions": input.subscribed_actions,
            }),
        )
        .await?;
    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(RegisterWebhookOutput {
            id: record.id,
            name: record.name,
            url: record.url,
            signing_secret: record.signing_secret,
            subscribed_actions: input.subscribed_actions,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[tokio::test]
    async fn signed_in_user_registers_https_webhook_and_rejects_ssrf() {
        let app = crate::test_app().await;

        let member_cookie = app.acting_as("usr_member", "member").await;
        app.post_json_with_cookie(
            "/api/webhooks",
            &member_cookie,
            &json!({
                "name": "Member hook",
                "url": "https://hooks.example.com/member",
                "subscribed_actions": ["incident.created"],
            }),
        )
        .await
        .assert_forbidden();

        let admin_cookie = app.acting_as("usr_admin", "admin").await;

        // Private loopback URL must be rejected by SSRF validation
        app.post_json_with_cookie(
            "/api/webhooks",
            &admin_cookie,
            &json!({
                "name": "Internal SSRF",
                "url": "http://127.0.0.1/hook",
                "subscribed_actions": ["incident.created"],
            }),
        )
        .await
        .assert_unprocessable();

        // Valid HTTPS webhook returns 201 with one-time signing_secret
        let res = app
            .post_json_with_cookie(
                "/api/webhooks",
                &admin_cookie,
                &json!({
                    "name": "PagerDuty",
                    "url": "https://hooks.example.com/beacon",
                    "subscribed_actions": ["incident.created", "incident.resolved"],
                }),
            )
            .await;
        res.assert_created();

        let body: serde_json::Value = res.json();
        assert!(body["id"].as_str().unwrap().starts_with("whk_"));
        assert!(body["signing_secret"]
            .as_str()
            .unwrap()
            .starts_with("whsec_"));
        assert_eq!(body["name"], "PagerDuty");
        assert_eq!(body["url"], "https://hooks.example.com/beacon");

        let audits = app.audit_entries(10).await;
        assert!(audits.iter().any(|a| a.action == "webhook.registered"));
    }
}
