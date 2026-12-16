use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_limits::ALLOWED_WEBHOOK_ACTIONS;

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/webhooks", handle)
        .name("webhooks.register_webhook")
        .summary("Register an outgoing webhook for incident alerts")
}

#[derive(Debug, Deserialize)]
struct RegisterWebhookForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    on_created: Option<String>,
    #[serde(default)]
    on_updated: Option<String>,
    #[serde(default)]
    on_resolved: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<RegisterWebhookForm>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("webhook_register", &session.user_id, 10, 600)?;

    let name = input.name.trim();
    let url = input.url.trim();
    let mut v = Validate::new();
    v.min_len("name", name, 2)
        .max_len("name", name, 80)
        .max_len("url", url, 2048);
    if let Err(err) = v.finish() {
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::settings::show_settings(),
                &Flash::error("Enter a webhook name and a valid HTTPS URL."),
            ));
        }
        return Err(err);
    }

    let mut actions = Vec::new();
    if input.on_created.is_some() {
        actions.push("incident.created".to_string());
    }
    if input.on_updated.is_some() {
        actions.push("incident.updated".to_string());
    }
    if input.on_resolved.is_some() {
        actions.push("incident.resolved".to_string());
    }
    if actions.is_empty() {
        actions = ALLOWED_WEBHOOK_ACTIONS
            .iter()
            .map(|a| (*a).to_string())
            .collect();
    }

    let options =
        RegisterWebhookOptions::new().allowed_actions(ALLOWED_WEBHOOK_ACTIONS.iter().copied());
    let record = match ctx
        .webhooks
        .register_with_options(
            crate::discovered_slabs::_webhooks::WEBHOOK_SCOPE,
            name,
            url,
            &actions,
            &options,
        )
        .await
    {
        Ok(rec) => rec,
        Err(err) => {
            if htmx::wants_html(&headers) {
                return Ok(htmx::flash_redirect(
                    &ctx.auth,
                    &headers,
                    jar,
                    crate::routes::settings::show_settings(),
                    &Flash::error(format!("Could not add webhook: {err}")),
                ));
            }
            return Err(err);
        }
    };

    let mut tx = ctx.db.begin().await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "webhook.registered",
            "webhook",
            &record.id,
            &json!({ "name": record.name, "url": record.url }),
        )
        .await?;
    tx.commit().await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success(format!(
            "Added webhook {}. Copy this signing secret now: {}",
            record.name, record.signing_secret
        )),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn registers_webhook_from_checkbox_form() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        app.post_plain_form_with_cookie(
            "/settings/webhooks",
            &cookie,
            "name=Slack+alerts&url=https://hooks.example.com/status&on_created=1&on_resolved=1",
        )
        .await
        .assert_redirect("/settings");

        let hooks = app
            .ctx
            .webhooks
            .list_for_scope(crate::discovered_slabs::_webhooks::WEBHOOK_SCOPE)
            .await
            .unwrap();
        assert_eq!(hooks.len(), 1);
        assert_eq!(hooks[0].name, "Slack alerts");
        assert!(hooks[0]
            .subscribed_actions_json
            .contains("incident.created"));
        assert!(hooks[0]
            .subscribed_actions_json
            .contains("incident.resolved"));
        assert!(!hooks[0]
            .subscribed_actions_json
            .contains("incident.updated"));
    }
}
