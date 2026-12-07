use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_action_tokens::verify_delete_token;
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
    uri: Uri,
    Path(webhook_id): Path<String>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    if let Err(err) = verify_delete_token(&ctx, &session.id, uri.path(), &headers) {
        // Tokens expire after four hours; reload the page so the next click carries a fresh one.
        if htmx::is_htmx(&headers) {
            return Ok(htmx::flash_redirect_for(
                &ctx.auth,
                &headers,
                jar,
                &format!(
                    "{}#outgoing-webhooks-card",
                    crate::routes::organizations::show_organization()
                ),
                &Flash::warning("This page had expired, so nothing was deleted. Try again."),
            ));
        }
        return Err(err);
    }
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
    use crate::discovered_slabs::_action_tokens::ACTION_TOKEN_HEADER;
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };
    use slabs::prelude::*;
    use slabs::test::{TestApp, TestResponse};

    struct Actor {
        cookie: String,
        session_id: String,
    }

    async fn actor(app: &TestApp, user_id: &str, role: &str) -> Actor {
        let (session, cookie) = app.ctx.auth.create_session(user_id, role, 7).await.unwrap();
        Actor {
            cookie: format!("{}={}", cookie.name(), cookie.value()),
            session_id: session.id,
        }
    }

    /// Send `DELETE` the way the organization page's Delete button does.
    async fn delete(
        app: &TestApp,
        actor: &Actor,
        path: &str,
        token: Option<&str>,
        htmx: bool,
    ) -> TestResponse {
        let mut req = Request::builder()
            .method(Method::DELETE)
            .uri(path)
            .header(header::COOKIE, &actor.cookie);
        if let Some(token) = token {
            req = req.header(ACTION_TOKEN_HEADER, token);
        }
        if htmx {
            req = req.header("hx-request", "true");
        }
        app.request(req.body(Body::empty()).unwrap()).await
    }

    fn token_for(app: &TestApp, actor: &Actor, path: &str) -> String {
        html::action_token(&app.ctx.auth, &actor.session_id, &Method::DELETE, path)
    }

    async fn register(app: &TestApp, name: &str) -> String {
        app.ctx
            .webhooks
            .register(
                "global",
                name,
                "https://hooks.example.com/ops",
                &["incident.created".to_string()],
            )
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn only_admin_can_delete_webhook_in_current_organization() {
        let app = crate::test_app().await;
        let hook_id = register(&app, "Ops Hook").await;
        let path = format!("/api/webhooks/{hook_id}");

        let member = actor(&app, "usr_member", "member").await;
        delete(
            &app,
            &member,
            &path,
            Some(&token_for(&app, &member, &path)),
            false,
        )
        .await
        .assert_forbidden();

        let admin = actor(&app, "usr_admin", "admin").await;
        delete(
            &app,
            &admin,
            &path,
            Some(&token_for(&app, &admin, &path)),
            true,
        )
        .await
        .assert_ok()
        .assert_contains("hx-swap-oob=\"delete\"")
        .assert_contains(&format!("webhook-row-{hook_id}"));

        delete(
            &app,
            &admin,
            &path,
            Some(&token_for(&app, &admin, &path)),
            false,
        )
        .await
        .assert_not_found();

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "webhook.deleted" && a.target_id == hook_id));
    }

    #[tokio::test]
    async fn rejects_missing_wrong_webhook_and_other_session_tokens() {
        let app = crate::test_app().await;
        let admin = actor(&app, "usr_admin", "admin").await;
        let other_admin = actor(&app, "usr_admin_two", "admin").await;
        let hook_id = register(&app, "Ops Hook").await;
        let other_id = register(&app, "Other Hook").await;
        let path = format!("/api/webhooks/{hook_id}");

        let for_other_hook = token_for(&app, &admin, &format!("/api/webhooks/{other_id}"));
        let for_other_session = token_for(&app, &other_admin, &path);
        let as_post = html::action_token(&app.ctx.auth, &admin.session_id, &Method::POST, &path);
        for token in [
            None,
            Some("invalid"),
            Some(for_other_hook.as_str()),
            Some(for_other_session.as_str()),
            Some(as_post.as_str()),
        ] {
            delete(&app, &admin, &path, token, false)
                .await
                .assert_forbidden();
        }

        let hooks = app.ctx.webhooks.list_for_scope("global").await.unwrap();
        assert!(
            hooks.iter().any(|hook| hook.id == hook_id),
            "a rejected token must not delete the webhook"
        );
    }

    #[tokio::test]
    async fn expired_page_sends_htmx_back_to_the_webhooks_card_with_a_warning() {
        let app = crate::test_app().await;
        let admin = actor(&app, "usr_admin", "admin").await;
        let hook_id = register(&app, "Ops Hook").await;

        delete(
            &app,
            &admin,
            &format!("/api/webhooks/{hook_id}"),
            Some("expired"),
            true,
        )
        .await
        .assert_ok()
        .assert_header(
            "hx-redirect",
            &format!(
                "{}#outgoing-webhooks-card",
                crate::routes::organizations::show_organization()
            ),
        );
    }

    #[tokio::test]
    async fn organization_page_renders_a_working_token_on_each_delete_button() {
        let app = crate::test_app().await;
        let admin = actor(&app, "usr_admin", "admin").await;
        let hook_id = register(&app, "Ops Hook").await;

        let page = app
            .get_with_cookie(
                crate::routes::organizations::show_organization(),
                &admin.cookie,
            )
            .await;
        page.assert_ok();
        let body = page.text();
        let token = body
            .split("X-CSRF-Token&quot;:&quot;")
            .nth(1)
            .and_then(|rest| rest.split("&quot;").next())
            .expect("Delete button carries an hx-headers action token");

        delete(
            &app,
            &admin,
            &format!("/api/webhooks/{hook_id}"),
            Some(token),
            true,
        )
        .await
        .assert_ok()
        .assert_contains(&format!("webhook-row-{hook_id}"));
    }
}
