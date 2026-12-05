use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{invitation_link, load_current_organization, sign_invitation, MAX_PEOPLE};

pub fn slab() -> SlabDef {
    SlabDef::post("/organization/invitations", handle)
        .name("organizations.invite")
        .summary("Invite someone to the current organization by email")
}

#[derive(Debug, Deserialize)]
struct InviteInput {
    #[serde(default)]
    email: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<InviteInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can invite people.",
        ));
    }

    let email = input.email.trim().to_lowercase();
    let mut v = Validate::new();
    v.email("email", &email);
    v.finish()?;

    ctx.rate_limit.check_pair(
        &format!("org_invite:ip:{ip}"),
        30,
        &format!("org_invite:user:{}", session.user_id),
        20,
        3600,
    )?;

    let (inviter_name,): (String,) = sqlx::query_as("SELECT name FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await?
        .unwrap_or_else(|| ("An admin".to_string(),));
    let inviter_name = inviter_name.replace(['\n', '\r'], " ");
    let org_name = org.name.replace(['\n', '\r'], " ");

    let mut tx = ctx.db.begin().await?;
    let already_member: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM organization_members m \
         JOIN users u ON u.id = m.user_id \
         WHERE m.organization_id = ? AND u.email = ?",
    )
    .bind(&org.id)
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await?;
    if already_member.is_some() {
        return Err(SlabError::conflict(
            "That person is already in this organization.",
        ));
    }

    let existing: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT id, accepted_at FROM organization_invitations \
         WHERE organization_id = ? AND email = ?",
    )
    .bind(&org.id)
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await?;

    let now = ctx.clock.now_rfc3339();
    let invitation_id = if let Some((id, accepted_at)) = existing {
        if accepted_at.is_some() {
            return Err(SlabError::conflict(
                "This invitation has already been used.",
            ));
        }
        sqlx::query(
            "UPDATE organization_invitations SET invited_by = ?, created_at = ? WHERE id = ?",
        )
        .bind(&session.user_id)
        .bind(&now)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
        id
    } else {
        let (people,): (i64,) = sqlx::query_as(
            "SELECT \
                (SELECT COUNT(*) FROM organization_members WHERE organization_id = ?) \
                + (SELECT COUNT(*) FROM organization_invitations \
                   WHERE organization_id = ? AND accepted_at IS NULL)",
        )
        .bind(&org.id)
        .bind(&org.id)
        .fetch_one(&mut *tx)
        .await?;
        if people >= MAX_PEOPLE {
            return Err(SlabError::conflict(
                "This organization already includes 5 other people.",
            ));
        }
        let id = id::new("inv");
        sqlx::query(
            "INSERT INTO organization_invitations \
                (id, organization_id, email, invited_by, created_at) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&org.id)
        .bind(&email)
        .bind(&session.user_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        id
    };

    let token = sign_invitation(&ctx, &invitation_id)?;
    let link = invitation_link(&ctx, &headers, &token);
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "invitation.sent",
            "organization_invitation",
            &invitation_id,
            &json!({ "email": email, "organization_id": org.id }),
        )
        .await?;
    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "send_alert_email",
            json!({
                "to": email,
                "subject": format!("Join {org_name} on Beacon"),
                "headline": format!("Join {org_name}"),
                "body": format!(
                    "{inviter_name} invited you to {org_name} on Beacon. Open the link to join. It works for 7 days."
                ),
                "cta_label": "Join organization",
                "cta_url": link,
            }),
        )
        .await?;
    tx.commit().await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        crate::routes::organizations::show_organization(),
        &Flash::success("Invitation sent."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    #[tokio::test]
    async fn admin_can_invite_five_people_and_a_member_cannot() {
        let app = crate::test_app().await;

        let stranger = app.acting_as("usr_stranger", "admin").await;
        app.post_form_with_cookie(
            "/organization/invitations",
            &stranger,
            "email=person@example.com",
        )
        .await
        .assert_forbidden();

        let signup = app
            .post_form(
                "/signup",
                "name=Alice&email=alice@example.com&password=strong-password-1",
            )
            .await;
        let admin_cookie = signup.session_cookie().expect("session cookie");

        for n in 1..=5 {
            app.post_form_with_cookie(
                "/organization/invitations",
                &admin_cookie,
                &format!("email=person{n}@example.com"),
            )
            .await
            .assert_redirect("/organization");
        }

        app.post_form_with_cookie(
            "/organization/invitations",
            &admin_cookie,
            "email=person6@example.com",
        )
        .await
        .assert_status(StatusCode::CONFLICT);

        let (pending,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_invitations WHERE accepted_at IS NULL",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(pending, 5);

        let jobs = app.enqueued_jobs().await;
        assert_eq!(
            jobs.iter()
                .filter(|job| job.job_name == "send_alert_email")
                .count(),
            5
        );
    }
}
