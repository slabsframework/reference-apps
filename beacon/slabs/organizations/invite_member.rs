use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{
    error_flash_message, invitation_link, load_current_organization, prefers_html_page,
    sign_invitation, MAX_PEOPLE,
};
use crate::discovered_slabs::_organizations::unverified_email_error;

pub fn slab() -> SlabDef {
    SlabDef::post("/organization/invitations", handle)
        .name("organizations.invite")
        .summary("Invite people to the current organization by email")
}

#[derive(Debug, Deserialize)]
struct InviteInput {
    #[serde(default)]
    email: String,
    #[serde(default = "default_role")]
    role: String,
    #[serde(default)]
    email_1: String,
    #[serde(default = "default_role")]
    role_1: String,
    #[serde(default)]
    email_2: String,
    #[serde(default = "default_role")]
    role_2: String,
    #[serde(default)]
    email_3: String,
    #[serde(default = "default_role")]
    role_3: String,
    #[serde(default)]
    email_4: String,
    #[serde(default = "default_role")]
    role_4: String,
    #[serde(default)]
    email_5: String,
    #[serde(default = "default_role")]
    role_5: String,
}

struct InviteEntry {
    email: String,
    role: String,
}

fn default_role() -> String {
    "member".to_string()
}

fn collect_invites(input: &InviteInput) -> SlabResult<Vec<InviteEntry>> {
    let mut raw_entries: Vec<(String, String)> = Vec::new();
    for (email_raw, role_raw) in [
        (&input.email_1, &input.role_1),
        (&input.email_2, &input.role_2),
        (&input.email_3, &input.role_3),
        (&input.email_4, &input.role_4),
        (&input.email_5, &input.role_5),
    ] {
        let email = email_raw.trim().to_lowercase();
        if !email.is_empty() {
            let role = role_raw.trim();
            let role = if role.is_empty() {
                "member".to_string()
            } else {
                role.to_string()
            };
            raw_entries.push((email, role));
        }
    }

    if !input.email.trim().is_empty() {
        let bulk_role = input.role.trim();
        let bulk_role = if bulk_role.is_empty() {
            "member".to_string()
        } else {
            bulk_role.to_string()
        };
        for value in input.email.split([',', ';', '\n', '\r']) {
            let email = value.trim().to_lowercase();
            if !email.is_empty() {
                raw_entries.push((email, bulk_role.clone()));
            }
        }
    }

    let mut invites: Vec<InviteEntry> = Vec::new();
    for (email, role) in raw_entries {
        if let Some(existing) = invites.iter().find(|entry| entry.email == email) {
            if existing.role != role {
                return Err(SlabError::validation(
                    "email",
                    format!("Choose one role for {email}."),
                ));
            }
            continue;
        }
        invites.push(InviteEntry { email, role });
    }

    if invites.is_empty() {
        return Err(SlabError::validation(
            "email",
            "Enter at least one email address.",
        ));
    }
    if invites.len() > MAX_PEOPLE as usize {
        return Err(SlabError::validation(
            "email",
            "Enter no more than 5 different email addresses.",
        ));
    }

    let mut v = Validate::new();
    for entry in &invites {
        v.email("email", &entry.email);
        v.one_of("role", &entry.role, &["admin", "member"]);
    }
    v.finish()?;

    Ok(invites)
}

fn is_flashable_error(err: &SlabError) -> bool {
    matches!(
        err,
        SlabError::Validation { .. }
            | SlabError::ValidationErrors(_)
            | SlabError::BadRequest(_)
            | SlabError::Forbidden(_)
            | SlabError::Conflict(_)
            | SlabError::TooManyRequests { .. }
    )
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<InviteInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    match perform_invite(&ctx, &ip, &headers, &jar, &session, &input).await {
        Ok(count) => Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            crate::routes::organizations::show_organization(),
            &Flash::success(if count == 1 {
                "Invitation sent.".to_string()
            } else {
                format!("{count} invitations sent.")
            }),
        )),
        Err(err) if prefers_html_page(&headers) && is_flashable_error(&err) => {
            Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::organizations::show_organization(),
                &Flash::error(error_flash_message(&err)),
            ))
        }
        Err(err) => Err(err),
    }
}

async fn perform_invite(
    ctx: &AppCtx,
    ip: &str,
    headers: &HeaderMap,
    jar: &CookieJar,
    session: &Session,
    input: &InviteInput,
) -> SlabResult<usize> {
    let org = load_current_organization(ctx, jar, &session.user_id, &session.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can invite people.",
        ));
    }

    let invites = collect_invites(input)?;

    let inviter_row: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT name, email_verified_at FROM users WHERE id = ?")
            .bind(&session.user_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    let (inviter_name, inviter_verified) =
        inviter_row.unwrap_or_else(|| ("An admin".to_string(), None));
    if inviter_verified.is_none() {
        return Err(unverified_email_error("inviting teammates"));
    }

    let invite_cost = u64::try_from(invites.len()).unwrap_or(u64::MAX);
    ctx.rate_limit
        .check_cost_in("org_invite_ip", ip, invite_cost, 15, 3_600)?;
    ctx.rate_limit
        .check_cost_in("org_invite_user", &session.user_id, invite_cost, 10, 3_600)?;
    for entry in &invites {
        ctx.rate_limit
            .check_in("org_invite_target", &entry.email, 2, 86_400)?;
    }

    let inviter_name = inviter_name.replace(['\n', '\r'], " ");
    let org_name = org.name.replace(['\n', '\r'], " ");

    let mut tx = ctx.db.begin().await?;
    let actor: Option<(String,)> = sqlx::query_as(
        "SELECT role FROM organization_members WHERE organization_id = ? AND user_id = ?",
    )
    .bind(&org.id)
    .bind(&session.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if !actor.is_some_and(|(role,)| role == "admin") {
        return Err(SlabError::forbidden(
            "Only an organization admin can invite people.",
        ));
    }
    for InviteEntry { email, role } in &invites {
        let already_member: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM organization_members m \
         JOIN users u ON u.id = m.user_id \
         WHERE m.organization_id = ? AND u.email = ?",
        )
        .bind(&org.id)
        .bind(email)
        .fetch_optional(&mut *tx)
        .await?;
        if already_member.is_some() {
            return Err(SlabError::conflict(format!(
                "{email} already belongs to this organization. No invitations were sent."
            )));
        }

        let existing: Option<(String, Option<String>)> = sqlx::query_as(
            "SELECT id, accepted_at FROM organization_invitations \
         WHERE organization_id = ? AND email = ?",
        )
        .bind(&org.id)
        .bind(email)
        .fetch_optional(&mut *tx)
        .await?;

        let now = ctx.clock.now_rfc3339();
        let invitation_id = if let Some((id, accepted_at)) = existing {
            if accepted_at.is_some() {
                return Err(SlabError::conflict(format!(
                    "The invitation for {email} has already been used. No invitations were sent."
                )));
            }
            sqlx::query(
                "UPDATE organization_invitations SET invited_by = ?, created_at = ?, role = ? WHERE id = ? AND organization_id = ?",
            )
            .bind(&session.user_id)
            .bind(&now)
            .bind(role)
            .bind(&id)
            .bind(&org.id)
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
                "An organization can have 5 people, including its creator and pending invitations. No invitations were sent.",
            ));
            }
            let id = id::new("inv");
            sqlx::query(
                "INSERT INTO organization_invitations \
                (id, organization_id, email, invited_by, created_at, role) \
             VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(&org.id)
            .bind(email)
            .bind(&session.user_id)
            .bind(&now)
            .bind(role)
            .execute(&mut *tx)
            .await?;
            id
        };

        let token = sign_invitation(ctx, &invitation_id)?;
        let link = invitation_link(ctx, headers, &token);
        ctx.audit
            .record_in_tx(
                &mut tx,
                Some(&session.user_id),
                "invitation.sent",
                "organization_invitation",
                &invitation_id,
                &json!({ "email": email, "organization_id": org.id, "role": role }),
            )
            .await?;
        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "send_alert_email",
                json!({
                    "organization_id": org.id,
                    "to": email,
                    "subject": format!("Join {org_name} on Beacon Probes"),
                    "headline": format!("Join {org_name}"),
                    "body": format!(
                        "{inviter_name} invited you to {org_name} on Beacon Probes. Open the link to join. It works for 7 days."
                    ),
                    "cta_label": "Join organization",
                    "cta_url": link,
                }),
            )
            .await?;
    }
    tx.commit().await?;

    Ok(invites.len())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    async fn verify_user_email(app: &slabs::test::TestApp, email: &str) {
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query("UPDATE users SET email_verified_at = ? WHERE email = ?")
            .bind(&now)
            .bind(email)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
    }

    async fn count_invitation_jobs(app: &slabs::test::TestApp) -> usize {
        app.enqueued_jobs()
            .await
            .into_iter()
            .filter(|job| {
                job.job_name == "send_alert_email" && job.payload_json.contains("Join organization")
            })
            .count()
    }

    #[tokio::test]
    async fn unverified_admin_cannot_send_invitations() {
        let app = crate::test_app().await;
        let signup = app
            .post_form(
                "/signup",
                "name=Unverified&email=unverified@example.com&password=strong-password-1",
            )
            .await;
        let cookie = signup.session_cookie().expect("session cookie");

        app.post_form_with_cookie(
            "/organization/invitations",
            &cookie,
            "email=victim@example.com",
        )
        .await
        .assert_forbidden();

        assert_eq!(count_invitation_jobs(&app).await, 0);
    }

    #[tokio::test]
    async fn admin_can_invite_four_people_and_non_members_cannot() {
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
        verify_user_email(&app, "alice@example.com").await;
        let admin_cookie = signup.session_cookie().expect("session cookie");

        for n in 1..=4 {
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
            "email=person5@example.com",
        )
        .await
        .assert_status(StatusCode::CONFLICT);

        let (pending,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_invitations WHERE accepted_at IS NULL",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(pending, 4);

        assert_eq!(count_invitation_jobs(&app).await, 4);
    }

    #[tokio::test]
    async fn invitation_roles_are_validated_and_applied_for_new_and_existing_accounts() {
        let app = crate::test_app().await;
        let signup = app
            .post_form(
                "/signup",
                "name=Alice&email=alice@example.com&password=strong-password-1",
            )
            .await;
        verify_user_email(&app, "alice@example.com").await;
        let cookie = signup.session_cookie().unwrap();
        app.post_form_with_cookie(
            "/organization/invitations",
            &cookie,
            "email=invalid@example.com&role=owner",
        )
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
        let (invalid,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_invitations WHERE email = 'invalid@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(invalid, 0);
        for (email, role, existing) in [
            ("new-admin@example.com", "admin", false),
            ("existing-admin@example.com", "admin", true),
            ("new-member@example.com", "member", false),
        ] {
            if existing {
                app.post_form(
                    "/signup",
                    &format!("name=Existing&email={email}&password=strong-password-2"),
                )
                .await
                .assert_redirect("/dashboard");
            }
            let form = if role == "member" {
                format!("email={email}")
            } else {
                format!("email={email}&role={role}")
            };
            app.post_form_with_cookie("/organization/invitations", &cookie, &form)
                .await
                .assert_redirect("/organization");
            let (invitation_id, org_id, stored_role): (String, String, String) = sqlx::query_as(
                "SELECT id, organization_id, role FROM organization_invitations WHERE email = ?",
            )
            .bind(email)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
            assert_eq!(stored_role, role);
            let token = super::super::_helpers::sign_invitation(&app.ctx, &invitation_id).unwrap();
            let accepted = if existing {
                app.post_plain_form(
                    &format!("/invitations/{token}"),
                    "password=strong-password-2",
                )
                .await
            } else {
                app.post_form(
                    "/signup",
                    &format!(
                        "name=Invited&email={email}&password=strong-password-2&invitation={token}"
                    ),
                )
                .await
            };
            let accepted_cookie = accepted.session_cookie().expect("accepted session");
            let (member_role,): (String,) = sqlx::query_as(
                "SELECT m.role FROM organization_members m JOIN users u ON u.id = m.user_id WHERE m.organization_id = ? AND u.email = ?",
            ).bind(&org_id).bind(email).fetch_one(app.ctx.db.reader()).await.unwrap();
            assert_eq!(member_role, role);
            let page = app.get_with_cookie("/organization", &accepted_cookie).await;
            page.assert_ok();
            assert_eq!(page.text().contains("Send invitations"), role == "admin");
        }
    }

    #[tokio::test]
    async fn resending_a_pending_invitation_updates_its_role() {
        let app = crate::test_app().await;
        let signup = app
            .post_form(
                "/signup",
                "name=Alice&email=alice@example.com&password=strong-password-1",
            )
            .await;
        verify_user_email(&app, "alice@example.com").await;
        let cookie = signup.session_cookie().unwrap();
        for role in ["admin", "member"] {
            app.post_form_with_cookie(
                "/organization/invitations",
                &cookie,
                &format!("email=person@example.com&role={role}"),
            )
            .await
            .assert_redirect("/organization");
            let (stored_role,): (String,) = sqlx::query_as(
                "SELECT role FROM organization_invitations WHERE email = 'person@example.com'",
            )
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
            assert_eq!(stored_role, role);
        }
        // Third invite to the same recipient within 24 hours is rate-limited.
        app.post_form_with_cookie(
            "/organization/invitations",
            &cookie,
            "email=person@example.com&role=admin",
        )
        .await
        .assert_status(StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn bulk_invites_normalize_deduplicate_and_resend_without_using_more_slots() {
        let app = crate::test_app().await;
        let signup = app
            .post_form(
                "/signup",
                "name=Alice&email=alice@example.com&password=strong-password-1",
            )
            .await;
        verify_user_email(&app, "alice@example.com").await;
        let cookie = signup.session_cookie().unwrap();
        app.post_form_with_cookie("/organization/invitations", &cookie,
            "email=ONE@Example.com%20,%20two@example.com;one@example.com%0Athree@example.com%0D%0Afour@example.com&role=admin")
            .await.assert_redirect("/organization");
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT email, role FROM organization_invitations ORDER BY email")
                .fetch_all(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(
            rows,
            vec![
                ("four@example.com".to_string(), "admin".to_string()),
                ("one@example.com".to_string(), "admin".to_string()),
                ("three@example.com".to_string(), "admin".to_string()),
                ("two@example.com".to_string(), "admin".to_string()),
            ]
        );
        assert_eq!(count_invitation_jobs(&app).await, 4);
        app.post_form_with_cookie(
            "/organization/invitations",
            &cookie,
            "email=one@example.com,two@example.com&role=member",
        )
        .await
        .assert_redirect("/organization");
        let (pending,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_invitations WHERE accepted_at IS NULL",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(pending, 4);
        let (role,): (String,) = sqlx::query_as(
            "SELECT role FROM organization_invitations WHERE email = 'one@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(role, "member");
        assert_eq!(count_invitation_jobs(&app).await, 6);
    }

    #[tokio::test]
    async fn invalid_member_and_overcapacity_batches_leave_no_partial_invites_or_emails() {
        let app = crate::test_app().await;
        let signup = app
            .post_form(
                "/signup",
                "name=Alice&email=alice@example.com&password=strong-password-1",
            )
            .await;
        verify_user_email(&app, "alice@example.com").await;
        let cookie = signup.session_cookie().unwrap();
        for form in [
            "email=valid@example.com,invalid-address",
            "email=%20,%0A;%20",
            "email=a@example.com,b@example.com,c@example.com,d@example.com,e@example.com,f@example.com",
        ] {
            app.post_form_with_cookie("/organization/invitations", &cookie, form)
                .await.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
        }
        app.post_form_with_cookie(
            "/organization/invitations",
            &cookie,
            "email=valid@example.com,alice@example.com",
        )
        .await
        .assert_status(StatusCode::CONFLICT);
        let (pending,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organization_invitations")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(pending, 0);
        assert_eq!(count_invitation_jobs(&app).await, 0);
        app.post_form_with_cookie(
            "/organization/invitations",
            &cookie,
            "email=a@example.com,b@example.com,c@example.com",
        )
        .await
        .assert_redirect("/organization");
        app.post_form_with_cookie(
            "/organization/invitations",
            &cookie,
            "email=a@example.com,d@example.com,e@example.com&role=admin",
        )
        .await
        .assert_status(StatusCode::CONFLICT);
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT email, role FROM organization_invitations ORDER BY email")
                .fetch_all(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(
            rows,
            vec![
                ("a@example.com".to_string(), "member".to_string()),
                ("b@example.com".to_string(), "member".to_string()),
                ("c@example.com".to_string(), "member".to_string()),
            ]
        );
        assert_eq!(count_invitation_jobs(&app).await, 3);
    }

    #[tokio::test]
    async fn per_row_invites_assign_individual_roles_and_reject_conflicting_duplicates() {
        let app = crate::test_app().await;
        let signup = app
            .post_form(
                "/signup",
                "name=Alice&email=alice@example.com&password=strong-password-1",
            )
            .await;
        verify_user_email(&app, "alice@example.com").await;
        let cookie = signup.session_cookie().unwrap();

        app.post_form_with_cookie(
            "/organization/invitations",
            &cookie,
            "email_1=bob@example.com&role_1=admin&email_2=bob@example.com&role_2=member",
        )
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);

        app.post_form_with_cookie(
            "/organization/invitations",
            &cookie,
            "email_1=bob@example.com&role_1=admin&email_2=carol@example.com&role_2=member&email_3=&role_3=admin",
        )
        .await
        .assert_redirect("/organization");

        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT email, role FROM organization_invitations ORDER BY email")
                .fetch_all(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(
            rows,
            vec![
                ("bob@example.com".to_string(), "admin".to_string()),
                ("carol@example.com".to_string(), "member".to_string()),
            ]
        );
        assert_eq!(count_invitation_jobs(&app).await, 2);
    }

    #[tokio::test]
    async fn browser_html_form_errors_flash_redirect_instead_of_generic_error_pages() {
        use axum::{
            body::Body,
            http::{header, Method, Request},
        };

        let app = crate::test_app().await;
        let signup = app
            .post_form(
                "/signup",
                "name=Alice&email=alice@example.com&password=strong-password-1",
            )
            .await;
        let cookie = signup.session_cookie().expect("session cookie");

        let browser_post = |cookie: &str, body: &str| {
            Request::builder()
                .method(Method::POST)
                .uri("/organization/invitations")
                .header(
                    header::ACCEPT,
                    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                )
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(header::COOKIE, cookie)
                .body(Body::from(body.to_string()))
                .unwrap()
        };

        // Unverified admin submitting from a browser gets a flash redirect with the real reason,
        // never a generic 403 error page.
        let unverified = app
            .request(browser_post(
                &cookie,
                "email_1=new-admin@example.com&role_1=admin",
            ))
            .await;
        unverified
            .assert_status(StatusCode::SEE_OTHER)
            .assert_redirect("/organization");
        let after_unverified = app
            .get_with_cookie(
                "/organization",
                &format!("{cookie}; {}", unverified.cookies()),
            )
            .await;
        after_unverified
            .assert_ok()
            .assert_contains("Verify your email address before inviting teammates.");

        // After verifying, conflict and validation errors also flash back to /organization.
        verify_user_email(&app, "alice@example.com").await;

        let conflict = app
            .request(browser_post(
                &cookie,
                "email_1=alice@example.com&role_1=admin",
            ))
            .await;
        conflict
            .assert_status(StatusCode::SEE_OTHER)
            .assert_redirect("/organization");
        let after_conflict = app
            .get_with_cookie(
                "/organization",
                &format!("{cookie}; {}", conflict.cookies()),
            )
            .await;
        after_conflict
            .assert_ok()
            .assert_contains("alice@example.com already belongs to this organization.");

        let validation = app
            .request(browser_post(
                &cookie,
                "email_1=bob@example.com&role_1=admin&email_2=bob@example.com&role_2=member",
            ))
            .await;
        validation
            .assert_status(StatusCode::SEE_OTHER)
            .assert_redirect("/organization");
        let after_validation = app
            .get_with_cookie(
                "/organization",
                &format!("{cookie}; {}", validation.cookies()),
            )
            .await;
        after_validation
            .assert_ok()
            .assert_contains("Choose one role for bob@example.com.");
    }
}
