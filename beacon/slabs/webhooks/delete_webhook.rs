use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{load_current_organization, webhook_scope_for_org};

pub fn slab() -> SlabDef {
    SlabDef::delete("/api/webhooks/{webhook_id}", handle)
        .name("webhooks.delete_webhook")
        .summary("Delete an outgoing webhook subscription in the current organization")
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
            "Only an organization admin can delete outgoing webhooks.",
        ));
    }
    ctx.rate_limit
        .check_in("webhook_delete", &org.id, 20, 300)?;

    let scope = webhook_scope_for_org(&org.id);
    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: current organization membership resolved before the query
    let res = sqlx::query("DELETE FROM slabs_webhooks WHERE id = ? AND scope_id = ?")
        .bind(&webhook_id)
        .bind(scope)
        .execute(&mut *tx)
        .await?;
    if res.rows_affected() == 0 {
        return Err(SlabError::not_found("webhook not found"));
    }

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "webhook.deleted",
            "webhook",
            &webhook_id,
            &json!({ "organization_id": org.id }),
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
        http::{header, Method, Request},
    };

    #[tokio::test]
    async fn only_admin_can_delete_webhook_in_current_organization() {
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

        let member_cookie = app.acting_as("usr_member", "member").await;
        app.delete_with_cookie(&format!("/api/webhooks/{}", hook.id), &member_cookie)
            .await
            .assert_forbidden();

        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        let htmx_req = Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/webhooks/{}", hook.id))
            .header(header::COOKIE, &admin_cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        app.request(htmx_req)
            .await
            .assert_ok()
            .assert_contains("hx-swap-oob=\"delete\"")
            .assert_contains(&format!("webhook-row-{}", hook.id));

        app.delete_with_cookie(&format!("/api/webhooks/{}", hook.id), &admin_cookie)
            .await
            .assert_not_found();

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "webhook.deleted" && a.target_id == hook.id));
    }
}
