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
    SlabDef::post(
        "/account/subscriptions/{organization_id}/unsubscribe",
        handle,
    )
    .name("settings.unsubscribe_organization")
    .summary("Unsubscribe the signed-in user from an organization's incident notifications")
}

#[derive(Debug, Serialize, Deserialize)]
struct UnsubscribeOrganizationOutput {
    organization_id: String,
    subscribed: bool,
    retained_in_list: bool,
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

    // slabs:allow-unscoped: scoped strictly to the signed-in user's own email address
    sqlx::query("DELETE FROM subscribers WHERE organization_id = ? AND email = ?")
        .bind(&organization_id)
        .bind(&email)
        .execute(&mut *tx)
        .await?;

    let membership: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM organization_members WHERE organization_id = ? AND user_id = ?",
    )
    .bind(&organization_id)
    .bind(&session.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let retained_in_list = membership.is_some();

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "subscriber.unsubscribed",
            "organization",
            &organization_id,
            &json!({
                "email": email,
                "retained_in_list": retained_in_list,
            }),
        )
        .await?;
    tx.commit().await?;

    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(UnsubscribeOrganizationOutput {
                organization_id,
                subscribed: false,
                retained_in_list,
            }),
        )
            .into_response());
    }

    let toast_message = format!("Unsubscribed from {org_name} incident notifications.");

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
                "kind": "info",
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
        &Flash::info(toast_message),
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
    async fn unsubscribe_removes_non_member_org_and_toggles_member_org_to_subscribe() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();

        app.post_plain_form("/account/subscriptions/org_beacon/unsubscribe", "")
            .await
            .assert_unauthorized();

        // Create an external organization that usr_member does NOT belong to.
        let external_org = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at)
             VALUES (?, 'External Status', 'external-status', ?)",
        )
        .bind(&external_org)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Subscribe usr_member to both org_beacon (member) and external_org (non-member).
        for org_id in ["org_beacon", external_org.as_str()] {
            sqlx::query(
                "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, confirmed_at)
                 VALUES (?, ?, 'usr_member@example.test', 1, ?, ?)",
            )
            .bind(id::new("sub"))
            .bind(org_id)
            .bind(&now)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        // Another user's subscription to the same org must remain untouched.
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, confirmed_at)
             VALUES (?, ?, 'other@example.test', 1, ?, ?)",
        )
        .bind(id::new("sub"))
        .bind(&external_org)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let member_cookie = app.acting_as("usr_member", "member").await;

        // Unsubscribing from external_org removes it from the list.
        let ext_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/account/subscriptions/{external_org}/unsubscribe"))
            .header(header::COOKIE, &member_cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let ext_res = app.request(ext_req).await;
        ext_res
            .assert_ok()
            .assert_contains("Beacon Probes")
            .assert_contains("Unsubscribe");
        assert!(!ext_res.text().contains("External Status"));
        assert!(!ext_res.text().contains(&external_org));

        // Unsubscribing from org_beacon (member) keeps it in the list with a Subscribe button.
        let mem_req = Request::builder()
            .method(Method::POST)
            .uri("/account/subscriptions/org_beacon/unsubscribe")
            .header(header::COOKIE, &member_cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let mem_res = app.request(mem_req).await;
        mem_res
            .assert_ok()
            .assert_contains("Beacon Probes")
            .assert_contains("Unsubscribed")
            .assert_contains("/account/subscriptions/org_beacon/subscribe")
            .assert_contains(">Subscribe</button>");
        assert!(!mem_res.text().contains("External Status"));

        // Other user's subscription was not affected.
        let (other_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM subscribers WHERE organization_id = ? AND email = 'other@example.test'",
        )
        .bind(&external_org)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(other_count, 1);

        // Missing org returns 404.
        app.post_empty_with_cookie(
            "/account/subscriptions/org_missing/unsubscribe",
            &member_cookie,
        )
        .await
        .assert_not_found();
    }
}
