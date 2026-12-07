use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_action_tokens::delete_token;
use crate::discovered_slabs::_limits::{ALLOWED_WEBHOOK_ACTIONS, MAX_WEBHOOKS_PER_ORG};
use crate::discovered_slabs::_organizations::{
    load_current_organization, require_verified_email, webhook_scope_for_org,
};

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
    pub delete_url: String,
    pub delete_token: String,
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
    // A webhook sends this organization's incident events to any URL. Someone who signed up
    // with another person's address must not be able to leave one behind for the owner.
    require_verified_email(&ctx, &session.user_id, "adding a webhook").await?;
    ctx.rate_limit
        .check_in("webhook_register", &org.id, 10, 600)?;

    let mut v = Validate::new();
    v.min_len("name", input.name.trim(), 2)
        .max_len("url", input.url.trim(), 2048);
    v.finish()?;

    // The framework trims and deduplicates actions, rejects any action outside the
    // allowlist, and counts existing webhooks in the same transaction as the insert.
    let options = RegisterWebhookOptions::new()
        .max_per_scope(MAX_WEBHOOKS_PER_ORG)
        .allowed_actions(ALLOWED_WEBHOOK_ACTIONS.iter().copied());
    let record = ctx
        .webhooks
        .scoped(webhook_scope_for_org(&org.id))
        .register_with_options(&input.name, &input.url, &input.subscribed_actions, &options)
        .await
        .map_err(|err| {
            if err.status_code() == StatusCode::CONFLICT {
                SlabError::conflict(format!(
                    "This organization already has {MAX_WEBHOOKS_PER_ORG} webhooks. Delete one before adding another."
                ))
            } else {
                err
            }
        })?;
    let actions: Vec<String> = serde_json::from_str(&record.subscribed_actions_json)
        .map_err(|e| SlabError::internal(format!("stored webhook actions are invalid: {e}")))?;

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
                "subscribed_actions": actions,
            }),
        )
        .await?;
    tx.commit().await?;

    let delete_url = crate::routes::webhooks::delete_webhook(&record.id);
    let delete_token = delete_token(&ctx, &session.id, &delete_url);

    Ok((
        StatusCode::CREATED,
        Json(RegisterWebhookOutput {
            id: record.id,
            name: record.name,
            url: record.url,
            signing_secret: record.signing_secret,
            subscribed_actions: actions,
            delete_url,
            delete_token,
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
        let id = body["id"].as_str().unwrap();
        assert_eq!(body["delete_url"], format!("/api/webhooks/{id}"));
        assert!(!body["delete_token"].as_str().unwrap().is_empty());

        let audits = app.audit_entries(10).await;
        assert!(audits.iter().any(|a| a.action == "webhook.registered"));
    }

    #[tokio::test]
    async fn registration_returns_working_session_bound_delete_token() {
        use crate::discovered_slabs::_action_tokens::ACTION_TOKEN_HEADER;
        use axum::{
            body::Body,
            http::{header, Method, Request},
        };

        let app = crate::test_app().await;
        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        let other_admin_cookie = app.acting_as("usr_admin_two", "admin").await;

        let res = app
            .post_json_with_cookie(
                "/api/webhooks",
                &admin_cookie,
                &json!({
                    "name": "Live Delete Hook",
                    "url": "https://hooks.example.com/live-delete",
                    "subscribed_actions": ["incident.created"],
                }),
            )
            .await;
        res.assert_created();

        let body: serde_json::Value = res.json();
        let hook_id = body["id"].as_str().unwrap();
        let delete_url = body["delete_url"].as_str().unwrap();
        let delete_token = body["delete_token"].as_str().unwrap();
        assert_eq!(delete_url, format!("/api/webhooks/{hook_id}"));

        // Token minted for admin's session must be rejected for a different session.
        let wrong_session = Request::builder()
            .method(Method::DELETE)
            .uri(delete_url)
            .header(header::COOKIE, &other_admin_cookie)
            .header(ACTION_TOKEN_HEADER, delete_token)
            .body(Body::empty())
            .unwrap();
        app.request(wrong_session).await.assert_forbidden();

        // Same session can delete the newly registered webhook immediately via HTMX.
        let delete_req = Request::builder()
            .method(Method::DELETE)
            .uri(delete_url)
            .header(header::COOKIE, &admin_cookie)
            .header(ACTION_TOKEN_HEADER, delete_token)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        app.request(delete_req)
            .await
            .assert_ok()
            .assert_contains("hx-swap-oob=\"delete\"")
            .assert_contains(&format!("webhook-row-{hook_id}"));

        let hooks = app.ctx.webhooks.list_for_scope("global").await.unwrap();
        assert!(hooks.iter().all(|hook| hook.id != hook_id));
    }

    #[tokio::test]
    async fn rejects_wildcard_actions_and_enforces_five_webhook_cap() {
        let app = crate::test_app().await;
        let admin_cookie = app.acting_as("usr_admin", "admin").await;

        app.post_json_with_cookie(
            "/api/webhooks",
            &admin_cookie,
            &json!({
                "name": "Wildcard hook",
                "url": "https://hooks.example.com/wildcard",
                "subscribed_actions": ["*"],
            }),
        )
        .await
        .assert_unprocessable();

        for idx in 0..5 {
            app.post_json_with_cookie(
                "/api/webhooks",
                &admin_cookie,
                &json!({
                    "name": format!("Hook {idx}"),
                    "url": format!("https://hooks.example.com/hook-{idx}"),
                    "subscribed_actions": ["incident.created"],
                }),
            )
            .await
            .assert_created();
        }

        let sixth = app
            .post_json_with_cookie(
                "/api/webhooks",
                &admin_cookie,
                &json!({
                    "name": "Sixth hook",
                    "url": "https://hooks.example.com/hook-5",
                    "subscribed_actions": ["incident.created"],
                }),
            )
            .await;
        assert_eq!(sixth.status, axum::http::StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn unverified_admin_cannot_add_a_webhook() {
        let app = crate::test_app().await;
        sqlx::query("UPDATE users SET email_verified_at = NULL WHERE id = 'usr_admin'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        let admin_cookie = app.acting_as("usr_admin", "admin").await;

        app.post_json_with_cookie(
            "/api/webhooks",
            &admin_cookie,
            &json!({
                "name": "Early hook",
                "url": "https://hooks.example.com/early",
                "subscribed_actions": ["incident.created"],
            }),
        )
        .await
        .assert_forbidden()
        .assert_contains("Verify your email address before adding a webhook.");
    }
}
