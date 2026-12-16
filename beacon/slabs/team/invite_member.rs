use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::load_brand;

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/team/invite", handle)
        .name("team.invite_member")
        .summary("Invite a teammate by email so they can sign in with a 6-digit code")
}

#[derive(Debug, Deserialize)]
struct InviteInput {
    #[serde(default)]
    email: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<InviteInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("team_invite", &session.user_id, 20, 3_600)?;

    let email = input.email.trim().to_ascii_lowercase();
    let mut v = Validate::new();
    v.email("email", &email);
    if let Err(err) = v.finish() {
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::settings::show_settings(),
                &Flash::error("Enter a valid email address."),
            ));
        }
        return Err(err);
    }

    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(ctx.db.reader())
        .await?;
    if existing.is_some() {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            crate::routes::settings::show_settings(),
            &Flash::info(format!("{email} is already on this team.")),
        ));
    }

    let brand = load_brand(&ctx).await;
    let now = ctx.clock.now_rfc3339();
    let invite_id = id::new("inv");
    let login_url = ctx.public_url(Some(&headers), crate::routes::auth::show_login());

    let mut tx = ctx.db.begin().await?;
    sqlx::query(
        "INSERT INTO team_invitations (id, email, invited_by, created_at) \
         VALUES (?, ?, ?, ?) \
         ON CONFLICT(email) DO UPDATE SET invited_by = excluded.invited_by, created_at = excluded.created_at, accepted_at = NULL",
    )
    .bind(&invite_id)
    .bind(&email)
    .bind(&session.user_id)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "send_alert_email",
            json!({
                "is_auth_email": true,
                "to": email,
                "subject": format!("You are invited to {}", brand.site_name),
                "headline": format!("Join {}", brand.site_name),
                "body": format!("A teammate invited you to manage monitors and post incident updates on {}. Sign in with your email address to get a 6-digit code.", brand.site_name),
                "cta_label": "Sign in",
                "cta_url": login_url,
            }),
        )
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "team.invited",
            "team_invitation",
            &invite_id,
            &json!({ "email": email }),
        )
        .await?;
    tx.commit().await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success(format!("Invitation sent to {email}.")),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn any_teammate_can_invite_by_email_without_role_or_verification_gates() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        app.post_plain_form_with_cookie(
            "/settings/team/invite",
            &cookie,
            "email=teammate@example.test",
        )
        .await
        .assert_redirect("/settings");

        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM team_invitations WHERE email = 'teammate@example.test' AND accepted_at IS NULL",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(count, 1);
        assert_eq!(app.enqueued_jobs().await.len(), 1);
    }
}
