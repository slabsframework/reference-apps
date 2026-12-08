use axum::{
    extract::{Path, State},
    http::{header::HeaderName, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{load_account_incident_subscriptions, render_incident_subscriptions_content};

pub fn slab() -> SlabDef {
    SlabDef::post("/account/subscriptions/{organization_id}/subscribe", handle)
        .name("settings.subscribe_organization")
        .summary(
            "Re-subscribe the signed-in user to incident notifications for an organization they belong to",
        )
}

#[derive(Debug, Serialize, Deserialize)]
struct SubscribeOrganizationOutput {
    organization_id: String,
    subscribed: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    Path(organization_id): Path<String>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit.check(
        &format!("account_subscription:{}", session.user_id),
        60,
        300,
    )?;

    let mut tx = ctx.db.begin().await?;

    let user_row: Option<(String,)> = sqlx::query_as("SELECT email FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((email,)) = user_row else {
        return Err(SlabError::not_found("Account not found."));
    };

    let org_row: Option<(String,)> = sqlx::query_as("SELECT name FROM organizations WHERE id = ?")
        .bind(&organization_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((org_name,)) = org_row else {
        return Err(SlabError::not_found("Organization not found."));
    };

    let membership: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM organization_members WHERE organization_id = ? AND user_id = ?",
    )
    .bind(&organization_id)
    .bind(&session.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if membership.is_none() {
        return Err(SlabError::forbidden(
            "You can only re-subscribe from Account to organizations you belong to.",
        ));
    }

    let now = ctx.clock.now_rfc3339();
    let sub_id = id::new("sub");
    sqlx::query(
        "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, confirmed_at)
         VALUES (?, ?, ?, 1, ?, ?)
         ON CONFLICT(organization_id, email) DO UPDATE SET
             confirmed = 1,
             confirmed_at = COALESCE(confirmed_at, excluded.confirmed_at)",
    )
    .bind(&sub_id)
    .bind(&organization_id)
    .bind(&email)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "subscriber.subscribed",
            "organization",
            &organization_id,
            &json!({ "email": email }),
        )
        .await?;
    tx.commit().await?;

    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(SubscribeOrganizationOutput {
                organization_id,
                subscribed: true,
            }),
        )
            .into_response());
    }

    let toast_message = format!("Subscribed to {org_name} incident notifications.");

    if htmx::is_htmx(&headers) {
        let subscriptions =
            load_account_incident_subscriptions(ctx.db.reader(), &session.user_id, &email).await?;
        let mut resp = (
            StatusCode::OK,
            render_incident_subscriptions_content(&subscriptions),
        )
            .into_response();
        let trigger_payload = json!({
            "beacon:toast": {
                "kind": "success",
                "message": toast_message,
            }
        });
        if let Ok(val) = HeaderValue::from_str(&trigger_payload.to_string()) {
            resp.headers_mut()
                .insert(HeaderName::from_static("hx-trigger"), val);
        }
        return Ok(resp);
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success(toast_message),
    ))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };
    use slabs::prelude::id;

    #[tokio::test]
    async fn member_can_resubscribe_and_non_member_is_forbidden() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();

        app.post_plain_form("/account/subscriptions/org_beacon/subscribe", "")
            .await
            .assert_unauthorized();

        let other_org = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at)
             VALUES (?, 'Other Org', 'other-org', ?)",
        )
        .bind(&other_org)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let member_cookie = app.acting_as("usr_member", "member").await;

        // Non-member cannot re-subscribe directly via /account.
        app.post_empty_with_cookie(
            &format!("/account/subscriptions/{other_org}/subscribe"),
            &member_cookie,
        )
        .await
        .assert_forbidden();

        // Member can subscribe via HTMX and gets the toggled Unsubscribe button.
        let req = Request::builder()
            .method(Method::POST)
            .uri("/account/subscriptions/org_beacon/subscribe")
            .header(header::COOKIE, &member_cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let res = app.request(req).await;
        res.assert_ok()
            .assert_contains("Beacon Probes")
            .assert_contains("Subscribed")
            .assert_contains("/account/subscriptions/org_beacon/unsubscribe")
            .assert_contains(">Unsubscribe</button>");

        let (confirmed,): (i64,) = sqlx::query_as(
            "SELECT confirmed FROM subscribers WHERE organization_id = 'org_beacon' AND email = 'usr_member@example.test'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(confirmed, 1);

        // Plain non-HTMX POST redirects back to /account.
        app.post_empty_with_cookie(
            "/account/subscriptions/org_beacon/subscribe",
            &member_cookie,
        )
        .await
        .assert_redirect("/account");

        // Missing org returns 404.
        app.post_empty_with_cookie(
            "/account/subscriptions/org_missing/subscribe",
            &member_cookie,
        )
        .await
        .assert_not_found();
    }
}
