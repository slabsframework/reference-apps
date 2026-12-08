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

use crate::discovered_slabs::_layout::{
    attach_subscriber_remove_tokens, render_subscriber_row, subscriber_invitation_state,
    SubscriberRow,
};
use crate::discovered_slabs::_organizations::load_current_organization;
use crate::discovered_slabs::_subscriptions::enqueue_confirmation_email_in_tx;

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/subscribers/{subscriber_id}/resend", handle)
        .name("subscribers.resend_invitation")
        .summary("Resend a confirmation email to a pending subscriber")
}

#[derive(Debug, Serialize, Deserialize)]
struct ResendInvitationOutput {
    id: String,
    email: String,
    invitation_sent_at: String,
    invitation_expires_at: String,
    status: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    Path(subscriber_id): Path<String>,
) -> SlabResult<Response> {
    let admin = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &admin.user_id, &admin.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can resend subscriber invitations.",
        ));
    }
    ctx.rate_limit
        .check_in("resend_inv_sub", &subscriber_id, 2, 900)?;
    ctx.rate_limit
        .check_in("resend_inv_admin", &admin.user_id, 10, 3_600)?;

    let mut tx = ctx.db.begin().await?;

    // slabs:allow-unscoped: current organization membership resolved before the query
    let row: Option<SubscriberRow> = sqlx::query_as(
        "SELECT s.id, s.email, s.confirmed, s.created_at, s.confirmed_at, s.invitation_sent_at,
                EXISTS (
                    SELECT 1 FROM organization_members m
                    JOIN users u ON u.id = m.user_id
                    WHERE m.organization_id = s.organization_id AND lower(u.email) = lower(s.email)
                ) AS is_member
         FROM subscribers s
         WHERE s.id = ? AND s.organization_id = ?",
    )
    .bind(&subscriber_id)
    .bind(&org.id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(mut sub) = row else {
        return Err(SlabError::not_found("subscriber not found"));
    };

    if sub.confirmed != 0 {
        return Err(SlabError::conflict("subscriber is already confirmed"));
    }

    let now = ctx.clock.now();
    let now_rfc = ctx.clock.now_rfc3339();

    let updated = sqlx::query(
        "UPDATE subscribers
         SET invitation_sent_at = ?
         WHERE id = ? AND organization_id = ? AND confirmed = 0",
    )
    .bind(&now_rfc)
    .bind(&sub.id)
    .bind(&org.id)
    .execute(&mut *tx)
    .await?;

    if updated.rows_affected() == 0 {
        return Err(SlabError::conflict("subscriber is already confirmed"));
    }

    enqueue_confirmation_email_in_tx(&ctx, &mut tx, &headers, &org.id, &sub.id, &sub.email).await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&admin.user_id),
            "subscriber.invitation_resent",
            "subscriber",
            &sub.id,
            &json!({ "email": sub.email }),
        )
        .await?;

    tx.commit().await?;

    sub.invitation_sent_at = Some(now_rfc.clone());
    let invite = subscriber_invitation_state(&sub, now);

    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(ResendInvitationOutput {
                id: sub.id,
                email: sub.email,
                invitation_sent_at: now_rfc,
                invitation_expires_at: invite.expires_at,
                status: "invitation_resent".to_string(),
            }),
        )
            .into_response());
    }

    let toast_message = format!("Confirmation invitation sent to {}.", sub.email);

    if htmx::is_htmx(&headers) {
        attach_subscriber_remove_tokens(&ctx, &admin.id, std::slice::from_mut(&mut sub));
        let mut resp = (StatusCode::OK, render_subscriber_row(&sub, now, true)).into_response();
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
        crate::routes::organizations::show_organization(),
        &Flash::success(toast_message),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };
    use std::time::Duration;

    async fn seed_subscriber(
        app: &slabs::test::TestApp,
        email: &str,
        confirmed: i64,
        created_at: &str,
        invitation_sent_at: Option<&str>,
    ) -> String {
        let sub_id = id::new("sub");
        let confirmed_at = if confirmed == 1 {
            Some(created_at)
        } else {
            None
        };
        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at, confirmed_at, invitation_sent_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&sub_id)
        .bind(email)
        .bind(confirmed)
        .bind(created_at)
        .bind(confirmed_at)
        .bind(invitation_sent_at)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sub_id
    }

    #[tokio::test]
    async fn enforces_admin_auth_and_validates_subscriber_state() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let pending_id = seed_subscriber(&app, "pending@example.com", 0, &now, Some(&now)).await;
        let confirmed_id =
            seed_subscriber(&app, "confirmed@example.com", 1, &now, Some(&now)).await;

        // Unauthenticated -> 401
        let unauth = Request::builder()
            .method(Method::POST)
            .uri(format!("/settings/subscribers/{pending_id}/resend"))
            .body(Body::empty())
            .unwrap();
        app.request(unauth).await.assert_unauthorized();

        // Non-admin -> 403
        let member_cookie = app.acting_as("usr_member", "member").await;
        app.post_empty_with_cookie(
            &format!("/settings/subscribers/{pending_id}/resend"),
            &member_cookie,
        )
        .await
        .assert_forbidden();

        let admin_cookie = app.acting_as("usr_admin", "admin").await;

        // Missing subscriber -> 404
        app.post_empty_with_cookie("/settings/subscribers/sub_missing/resend", &admin_cookie)
            .await
            .assert_not_found();

        // Already confirmed -> 409
        app.post_empty_with_cookie(
            &format!("/settings/subscribers/{confirmed_id}/resend"),
            &admin_cookie,
        )
        .await
        .assert_status(StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn admin_resends_expired_invitation_via_htmx_and_refreshes_expiry() {
        let app = crate::test_app().await;
        let initial_sent = app.ctx.clock.now_rfc3339();
        let sub_id = seed_subscriber(
            &app,
            "expired@example.com",
            0,
            &initial_sent,
            Some(&initial_sent),
        )
        .await;

        // Advance clock past 48 hours so the original invitation expires
        app.advance_time(Duration::from_secs(49 * 3600));

        let admin_cookie = app.acting_as("usr_admin", "admin").await;

        // Organization page shows the invitation as expired before resend
        app.get_with_cookie("/organization", &admin_cookie)
            .await
            .assert_ok()
            .assert_contains("expired@example.com")
            .assert_contains("Invitation expired")
            .assert_contains("Resend invitation");

        // Resend via HTMX
        let req = Request::builder()
            .method(Method::POST)
            .uri(format!("/settings/subscribers/{sub_id}/resend"))
            .header(header::COOKIE, &admin_cookie)
            .header("hx-request", "true")
            .body(Body::empty())
            .unwrap();
        let res = app.request(req).await;
        res.assert_ok()
            .assert_contains(&format!("id=\"subscriber-row-{sub_id}\""))
            .assert_contains("expired@example.com")
            .assert_contains("Pending")
            .assert_contains("Expires ")
            .assert_contains("Resend invitation")
            .assert_contains(&format!("action=\"/settings/subscribers/{sub_id}/remove\""));
        assert!(
            !res.text().contains("Invitation expired"),
            "resent row must no longer show Invitation expired"
        );
        let hx_trigger = res
            .headers
            .get("hx-trigger")
            .and_then(|v| v.to_str().ok())
            .expect("HTMX resend response should emit hx-trigger toast");
        assert!(hx_trigger.contains("beacon:toast"));
        assert!(hx_trigger.contains("expired@example.com"));

        // invitation_sent_at was updated
        let (updated_sent,): (Option<String>,) =
            sqlx::query_as("SELECT invitation_sent_at FROM subscribers WHERE id = ?")
                .bind(&sub_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_ne!(updated_sent.as_deref(), Some(initial_sent.as_str()));

        // Fresh signed confirmation email was enqueued and works
        assert_eq!(app.drain_jobs().await, 1);
        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, "expired@example.com");
        assert!(emails[0]
            .text_body
            .contains(&format!("/subscribe/confirm?id={sub_id}")));

        // Audit entry recorded
        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "subscriber.invitation_resent" && a.target_id == sub_id));
    }

    #[tokio::test]
    async fn supports_plain_form_redirect_and_json_responses() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let sub_id = seed_subscriber(&app, "ops@example.com", 0, &now, Some(&now)).await;
        let admin_cookie = app.acting_as("usr_admin", "admin").await;

        // Plain non-HTMX form POST redirects back to /organization
        app.post_empty_with_cookie(
            &format!("/settings/subscribers/{sub_id}/resend"),
            &admin_cookie,
        )
        .await
        .assert_redirect("/organization");

        // JSON request returns structured payload
        let json_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/settings/subscribers/{sub_id}/resend"))
            .header(header::COOKIE, &admin_cookie)
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let json_res = app.request(json_req).await;
        json_res.assert_ok();
        let body: ResendInvitationOutput = json_res.json();
        assert_eq!(body.id, sub_id);
        assert_eq!(body.email, "ops@example.com");
        assert_eq!(body.status, "invitation_resent");
    }
}
