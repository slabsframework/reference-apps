use axum::{
    extract::State,
    http::{header, HeaderMap},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::Brand;
use crate::discovered_slabs::_limits::{max_organizations_global, organization_limit_message};
use crate::discovered_slabs::_organizations::{
    accept_invitation_in_tx, apply_bound_session, bind_session_in_tx, default_organization_name,
    invitation_id_from_token, load_invitation, role_label, settings_id_for_org, unique_org_slug,
};
use crate::discovered_slabs::_passwords::{MAX_PASSWORD_CHARS, MIN_PASSWORD_CHARS};
use crate::discovered_slabs::_subscriptions::enqueue_confirmation_email_in_tx;

pub fn slab() -> SlabDef {
    SlabDef::post("/signup", handle)
        .name("auth.signup")
        .summary(
            "Register an operator account and start an organization, or join from an invitation",
        )
        .public()
}

#[derive(Debug, Deserialize)]
struct SignupInput {
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    invitation: String,
}

fn sanitize_line(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|c| {
            if matches!(c, '\n' | '\r' | '\t') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() > 256 {
        let mut out: String = trimmed.chars().take(253).collect();
        out.push_str("...");
        out
    } else {
        trimmed.to_string()
    }
}

fn header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(sanitize_line)
        .filter(|v| !v.is_empty())
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<SignupInput>,
) -> SlabResult<Response> {
    let name = input.name.trim().to_string();
    let email = input.email.trim().to_lowercase();
    let invitation_token = input.invitation.trim().to_string();

    let mut v = Validate::new();
    v.min_len("name", &name, 2);
    v.max_len("name", &name, 100);
    v.email("email", &email);
    v.password_len(
        "password",
        &input.password,
        MIN_PASSWORD_CHARS,
        MAX_PASSWORD_CHARS,
    );
    v.finish()?;

    ctx.rate_limit.check_in("signup_ip", &ip, 5, 3_600)?;
    ctx.rate_limit.check_in("signup_email", &email, 3, 3_600)?;

    let invitation_id = if invitation_token.is_empty() {
        None
    } else {
        Some(
            invitation_id_from_token(&ctx, &invitation_token)
                .map_err(|_| SlabError::bad_request("This invitation is invalid or expired."))?,
        )
    };

    // Pre-check duplicate email, invitation validity, and global organization cap
    // BEFORE running Argon2id so invalid or capped signups cannot amplify CPU usage.
    let pre_existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(ctx.db.reader())
        .await?;
    if pre_existing.is_some() {
        return Err(SlabError::conflict(
            "an account with that email address already exists",
        ));
    }
    if let Some(inv_id) = invitation_id.as_deref() {
        let pre_inv = load_invitation(ctx.db.reader(), inv_id)
            .await?
            .ok_or_else(|| SlabError::bad_request("This invitation is invalid or expired."))?;
        if pre_inv.accepted_at.is_some() {
            return Err(SlabError::conflict(
                "This invitation has already been used.",
            ));
        }
        if pre_inv.email != email {
            return Err(SlabError::bad_request(
                "This invitation is for a different email address.",
            ));
        }
    } else {
        let (org_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organizations")
            .fetch_one(ctx.db.reader())
            .await?;
        if org_count >= max_organizations_global() {
            return Err(SlabError::too_many_requests(
                300,
                organization_limit_message(),
            ));
        }
    }

    let password_hash = ctx.auth.hash_password(&input.password).await?;

    let mut tx = ctx.db.begin().await?;

    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?;
    if existing.is_some() {
        return Err(SlabError::conflict(
            "an account with that email address already exists",
        ));
    }

    let invitation = if let Some(invitation_id) = invitation_id.as_deref() {
        let invitation = load_invitation(&mut *tx, invitation_id)
            .await?
            .ok_or_else(|| SlabError::bad_request("This invitation is invalid or expired."))?;
        if invitation.accepted_at.is_some() {
            return Err(SlabError::conflict(
                "This invitation has already been used.",
            ));
        }
        if invitation.email != email {
            return Err(SlabError::bad_request(
                "This invitation is for a different email address.",
            ));
        }
        Some(invitation)
    } else {
        let (org_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organizations")
            .fetch_one(&mut *tx)
            .await?;
        if org_count >= max_organizations_global() {
            return Err(SlabError::too_many_requests(
                300,
                organization_limit_message(),
            ));
        }
        None
    };
    let role = invitation.as_ref().map_or("admin", |inv| inv.role.as_str());

    let user_id = id::new("usr");
    let created_at = ctx.clock.now_rfc3339();
    let email_verified_at: Option<&str> = invitation.as_ref().map(|_| created_at.as_str());

    sqlx::query(
        "INSERT INTO users (id, email, name, password_hash, role, email_verified_at, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&user_id)
    .bind(&email)
    .bind(&name)
    .bind(&password_hash)
    .bind(role)
    .bind(email_verified_at)
    .bind(&created_at)
    .execute(&mut *tx)
    .await?;

    let (org_id, org_name, org_slug, org_role, inviter_summary) =
        if let Some(invitation) = invitation.as_ref() {
            let org_id =
                accept_invitation_in_tx(&mut tx, &invitation.id, &user_id, &created_at).await?;
            let inviter: Option<(String, String)> =
                sqlx::query_as("SELECT name, email FROM users WHERE id = ?")
                    .bind(&invitation.invited_by)
                    .fetch_optional(&mut *tx)
                    .await?;
            let inviter_summary = match inviter {
                Some((inviter_name, inviter_email)) => format!(
                    "{} ({inviter_email}, {})",
                    sanitize_line(&inviter_name),
                    invitation.invited_by
                ),
                None => invitation.invited_by.clone(),
            };
            ctx.audit
                .record_in_tx(
                    &mut tx,
                    Some(&user_id),
                    "invitation.accepted",
                    "organization_invitation",
                    &invitation.id,
                    &json!({ "organization_id": org_id }),
                )
                .await?;
            (
                org_id,
                invitation.organization_name.clone(),
                invitation.organization_slug.clone(),
                invitation.role.clone(),
                Some(inviter_summary),
            )
        } else {
            let org_id = id::new("org");
            let org_name = default_organization_name(&name);
            let slug = unique_org_slug(&mut *tx, &org_name, &org_id).await?;
            sqlx::query(
                "INSERT INTO organizations (id, name, slug, created_at, created_by) \
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(&org_id)
            .bind(&org_name)
            .bind(&slug)
            .bind(&created_at)
            .bind(&user_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO settings (id, site_name, tagline, logo_blob_id, updated_at) \
                 VALUES (?, ?, ?, NULL, ?)",
            )
            .bind(settings_id_for_org(&org_id))
            .bind(&org_name)
            .bind(Brand::default().tagline)
            .bind(&created_at)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
                 VALUES (?, ?, 'admin', ?)",
            )
            .bind(&org_id)
            .bind(&user_id)
            .bind(&created_at)
            .execute(&mut *tx)
            .await?;
            ctx.audit
                .record_in_tx(
                    &mut tx,
                    Some(&user_id),
                    "organization.created",
                    "organization",
                    &org_id,
                    &json!({ "name": org_name }),
                )
                .await?;
            (org_id, org_name, slug, "admin".to_string(), None)
        };

    let existing_subscriber: Option<(String, i64)> = sqlx::query_as(
        "SELECT id, confirmed FROM subscribers WHERE organization_id = ? AND email = ?",
    )
    .bind(&org_id)
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await?;

    let new_subscriber_id = id::new("sub");
    let (subscriber_id, subscriber_note) = if invitation.is_some() {
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, confirmed_at)
             VALUES (?, ?, ?, 1, ?, ?)
             ON CONFLICT(organization_id, email) DO UPDATE SET
                 confirmed = 1,
                 confirmed_at = COALESCE(confirmed_at, excluded.confirmed_at)",
        )
        .bind(&new_subscriber_id)
        .bind(&org_id)
        .bind(&email)
        .bind(&created_at)
        .bind(&created_at)
        .execute(&mut *tx)
        .await?;

        match existing_subscriber {
            Some((id, 1)) => (id, "Already confirmed before signup"),
            Some((id, _)) => (id, "Pending subscription confirmed on signup"),
            None => (new_subscriber_id, "Subscribed and confirmed on signup"),
        }
    } else {
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, invitation_sent_at)
             VALUES (?, ?, ?, 0, ?, ?)
             ON CONFLICT(organization_id, email) DO UPDATE SET
                 invitation_sent_at = CASE WHEN confirmed = 0 THEN excluded.invitation_sent_at ELSE invitation_sent_at END",
        )
        .bind(&new_subscriber_id)
        .bind(&org_id)
        .bind(&email)
        .bind(&created_at)
        .bind(&created_at)
        .execute(&mut *tx)
        .await?;

        let (sub_id, already_confirmed) = match existing_subscriber {
            Some((id, 1)) => (id, true),
            Some((id, _)) => (id, false),
            None => (new_subscriber_id, false),
        };
        if !already_confirmed {
            enqueue_confirmation_email_in_tx(&ctx, &mut tx, &headers, &org_id, &sub_id, &email)
                .await?;
        }
        let note = if already_confirmed {
            "Already confirmed before signup"
        } else {
            "Pending email verification"
        };
        (sub_id, note)
    };

    let bound = bind_session_in_tx(&ctx, &mut tx, &jar, &user_id, role, Some(&org_id)).await?;

    let _audit_id = ctx
        .audit
        .record_in_tx(
            &mut tx,
            Some(&user_id),
            "user.signup",
            "user",
            &user_id,
            &json!({ "role": role, "organization_id": org_id }),
        )
        .await?;

    let notify_recipients = crate::signup_notify_emails();
    if !notify_recipients.is_empty()
        && ctx
            .rate_limit
            .check_in("signup_notify", "global", 10, 3_600)
            .is_ok()
    {
        let safe_name = sanitize_line(&name);
        let safe_org_name = sanitize_line(&org_name);
        let mut lines = vec![
            format!("Name: {safe_name}"),
            format!("Email: {email}"),
            format!("User ID: {user_id}"),
            format!("Signed up at: {created_at}"),
            format!("Account role: {}", role_label(role)),
            format!("Organization: {safe_org_name} ({org_id}, slug: {org_slug})"),
            format!("Organization role: {}", role_label(&org_role)),
            format!("Incident alerts: {subscriber_note} ({subscriber_id})"),
        ];
        if let Some(invitation) = invitation.as_ref() {
            lines.push("Signup path: Accepted organization invitation".to_string());
            lines.push(format!("Invitation ID: {}", invitation.id));
            lines.push(format!("Invited at: {}", invitation.created_at));
            if let Some(inviter) = inviter_summary.as_deref() {
                lines.push(format!("Invited by: {inviter}"));
            }
        } else {
            lines.push("Signup path: Direct signup (started new organization)".to_string());
        }
        lines.push(format!("IP address: {}", sanitize_line(&ip)));
        if let Some(ua) = header_value(&headers, header::USER_AGENT.as_str()) {
            lines.push(format!("User-Agent: {ua}"));
        }
        if let Some(lang) = header_value(&headers, header::ACCEPT_LANGUAGE.as_str()) {
            lines.push(format!("Accept-Language: {lang}"));
        }
        if let Some(referer) = header_value(&headers, header::REFERER.as_str()) {
            lines.push(format!("Referer: {referer}"));
        }
        if let Some(origin) = header_value(&headers, header::ORIGIN.as_str()) {
            lines.push(format!("Origin: {origin}"));
        }
        if let Some(host) = header_value(&headers, header::HOST.as_str()) {
            lines.push(format!("Host: {host}"));
        }
        if let Some(region) = header_value(&headers, "fly-region") {
            lines.push(format!("Fly region: {region}"));
        }
        if let Some(country) = header_value(&headers, "cf-ipcountry") {
            lines.push(format!("Country: {country}"));
        }

        let dashboard_url = ctx.public_url(Some(&headers), crate::routes::status::show_status());
        let body = lines.join("\n");
        let subject = format!("New Beacon signup: {safe_name} ({email})");

        for recipient in notify_recipients {
            ctx.jobs
                .enqueue_in_tx(
                    &mut tx,
                    "send_alert_email",
                    json!({
                        "to": recipient,
                        "subject": subject,
                        "headline": "New user signed up",
                        "body": body,
                        "cta_label": "Open Beacon",
                        "cta_url": dashboard_url,
                    }),
                )
                .await?;
        }
    }

    tx.commit().await?;

    let message = if invitation.is_some() {
        "You joined the organization. You are subscribed to incident alerts."
    } else {
        "Account created. We emailed you a confirmation link. Open it in this browser to verify your email address and start incident alerts."
    };
    let jar = apply_bound_session(&ctx, jar, bound);
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_status(),
        &Flash::success(message),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn signup_starts_an_organization_for_each_account() {
        let app = crate::test_app().await;

        let first = app
            .post_form(
                "/signup",
                "name=Alice+Admin&email=alice@example.com&password=strong-password-1",
            )
            .await;
        first.assert_redirect("/dashboard");
        assert!(first.session_cookie().is_some());

        let (first_role, first_verified): (String, Option<String>) = sqlx::query_as(
            "SELECT role, email_verified_at FROM users WHERE email = 'alice@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(first_role, "admin");
        assert!(first_verified.is_none());

        let (alice_sub_confirmed,): (i64,) =
            sqlx::query_as("SELECT confirmed FROM subscribers WHERE email = 'alice@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(alice_sub_confirmed, 0);

        let second = app
            .post_form(
                "/signup",
                "name=Bob+Member&email=bob@example.com&password=strong-password-2",
            )
            .await;
        second.assert_redirect("/dashboard");
        assert!(second.session_cookie().is_some());

        let (second_role,): (String,) =
            sqlx::query_as("SELECT role FROM users WHERE email = 'bob@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(second_role, "admin");

        let memberships: Vec<(String, String)> = sqlx::query_as(
            "SELECT u.email, m.role \
             FROM organization_members m \
             JOIN users u ON u.id = m.user_id \
             WHERE u.email IN ('alice@example.com', 'bob@example.com') \
             ORDER BY u.email ASC",
        )
        .fetch_all(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(
            memberships,
            vec![
                ("alice@example.com".to_string(), "admin".to_string()),
                ("bob@example.com".to_string(), "admin".to_string()),
            ]
        );
        let (org_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organizations")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(org_count, 3);

        let duplicate = app
            .post_form(
                "/signup",
                "name=Alice+Again&email=alice@example.com&password=strong-password-3",
            )
            .await;
        duplicate.assert_status(StatusCode::CONFLICT);

        let entries = app.audit_entries(10).await;
        let signup_events: Vec<_> = entries
            .iter()
            .filter(|e| e.action == "user.signup")
            .collect();
        assert_eq!(signup_events.len(), 2);
    }

    #[tokio::test]
    async fn invitation_signup_joins_the_organization_instead_of_creating_one() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let invitation_id = id::new("inv");
        sqlx::query(
            "INSERT INTO organization_invitations \
                (id, organization_id, email, invited_by, created_at) \
             VALUES (?, 'org_beacon', 'invitee@example.com', 'usr_seed', ?)",
        )
        .bind(&invitation_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        let token =
            crate::discovered_slabs::_organizations::sign_invitation(&app.ctx, &invitation_id)
                .unwrap();

        let mismatched = app
            .post_form(
                "/signup",
                &format!(
                    "name=Wrong+Person&email=other@example.com&password=strong-password-1&invitation={token}"
                ),
            )
            .await;
        mismatched.assert_status(StatusCode::BAD_REQUEST);
        let (users,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM users WHERE email = 'other@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(users, 0);

        app.post_form(
            "/signup",
            &format!(
                "name=Invited+Person&email=invitee@example.com&password=strong-password-1&invitation={token}"
            ),
        )
        .await
        .assert_redirect("/dashboard");

        let (role, org_id, verified_at): (String, String, Option<String>) = sqlx::query_as(
            "SELECT u.role, m.organization_id, u.email_verified_at \
             FROM users u \
             JOIN organization_members m ON m.user_id = u.id \
             WHERE u.email = 'invitee@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(role, "member");
        assert_eq!(org_id, "org_beacon");
        assert!(verified_at.is_some());
        let (org_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organizations")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(org_count, 1);
    }

    #[tokio::test]
    async fn notifies_configured_recipient_with_full_user_and_request_details() {
        let app =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;

        crate::with_signup_notify_email(Some("owner@example.test"), async {
            let req = axum::http::Request::builder()
                .method(axum::http::Method::POST)
                .uri("/signup")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(header::HOST, "beaconprobes.com")
                .header(header::USER_AGENT, "BeaconBrowser/1.0")
                .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
                .header(header::REFERER, "https://beaconprobes.com/login")
                .header("fly-region", "iad")
                .body(axum::body::Body::from(
                    "name=Jane+Doe&email=jane@example.com&password=strong-password-1",
                ))
                .unwrap();
            app.request(req).await.assert_redirect("/dashboard");
            assert_eq!(app.drain_jobs().await, 2);
        })
        .await;

        let emails = app.sent_emails().await;
        let email = emails
            .iter()
            .find(|e| e.to_addr == "owner@example.test")
            .expect("signup notify email");
        assert_eq!(email.to_addr, "owner@example.test");
        assert_eq!(
            email.subject,
            "New Beacon signup: Jane Doe (jane@example.com)"
        );
        let text = &email.text_body;
        assert!(text.contains("Name: Jane Doe"));
        assert!(text.contains("Email: jane@example.com"));
        assert!(text.contains("User ID: usr_"));
        assert!(text.contains("Account role: Admin"));
        assert!(text.contains("Organization: Jane's Organization (org_"));
        assert!(text.contains("slug: jane-s-organization"));
        assert!(text.contains("Organization role: Admin"));
        assert!(text.contains("Signup path: Direct signup (started new organization)"));
        assert!(text.contains("Incident alerts: Pending email verification (sub_"));
        assert!(text.contains("IP address:"));
        assert!(text.contains("User-Agent: BeaconBrowser/1.0"));
        assert!(text.contains("Accept-Language: en-US,en;q=0.9"));
        assert!(text.contains("Referer: https://beaconprobes.com/login"));
        assert!(text.contains("Host: beaconprobes.com"));
        assert!(text.contains("Fly region: iad"));
        assert!(text.contains("Open Beacon: https://beaconprobes.com/dashboard"));
        let html = email.html_body.as_deref().expect("html_body");
        assert!(html.contains("href=\"https://beaconprobes.com/dashboard\""));
    }

    #[tokio::test]
    async fn invitation_signup_notification_includes_inviter_and_invitation_details() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let invitation_id = id::new("inv");
        sqlx::query(
            "INSERT INTO organization_invitations \
                (id, organization_id, email, invited_by, created_at, role) \
             VALUES (?, 'org_beacon', 'teammate@example.com', 'usr_admin', ?, 'admin')",
        )
        .bind(&invitation_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        let token =
            crate::discovered_slabs::_organizations::sign_invitation(&app.ctx, &invitation_id)
                .unwrap();

        crate::with_signup_notify_email(Some("owner@example.test"), async {
            app.post_form(
                "/signup",
                &format!(
                    "name=Sam+Ops&email=teammate@example.com&password=strong-password-1&invitation={token}"
                ),
            )
            .await
            .assert_redirect("/dashboard");
            assert_eq!(app.drain_jobs().await, 1);
        })
        .await;

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        let text = &emails[0].text_body;
        assert!(text.contains("Signup path: Accepted organization invitation"));
        assert!(text.contains(&format!("Invitation ID: {invitation_id}")));
        assert!(text.contains("Invited by: usr_admin (usr_admin@example.test, usr_admin)"));
        assert!(text.contains("Organization role: Admin"));
        assert!(text.contains("Open Beacon: http://127.0.0.1:3000/dashboard"));
    }

    #[tokio::test]
    async fn signup_creates_first_name_organization_and_never_joins_default_probes_org() {
        let app = crate::test_app().await;
        let stale_org_cookie = app
            .ctx
            .auth
            .sign_cookie(
                crate::discovered_slabs::_organizations::ORG_COOKIE,
                crate::discovered_slabs::_organizations::DEFAULT_ORGANIZATION_ID,
                std::time::Duration::from_secs(3600),
            )
            .unwrap();
        let stale_header = format!("{}={}", stale_org_cookie.name(), stale_org_cookie.value());

        let signup = app
            .post_form_with_cookie(
                "/signup",
                &stale_header,
                "name=Dana+Ops&email=dana@example.com&password=strong-password-1",
            )
            .await;
        signup.assert_redirect("/dashboard");

        let memberships: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT m.organization_id, o.name, m.role \
             FROM organization_members m \
             JOIN organizations o ON o.id = m.organization_id \
             JOIN users u ON u.id = m.user_id \
             WHERE u.email = 'dana@example.com'",
        )
        .fetch_all(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(memberships.len(), 1);
        assert_ne!(
            memberships[0].0,
            crate::discovered_slabs::_organizations::DEFAULT_ORGANIZATION_ID
        );
        assert_eq!(memberships[0].1, "Dana's Organization");
        assert_eq!(memberships[0].2, "admin");

        let (sub_org_id,): (String,) = sqlx::query_as(
            "SELECT organization_id FROM subscribers WHERE email = 'dana@example.com'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(sub_org_id, memberships[0].0);

        let (site_name,): (String,) = sqlx::query_as("SELECT site_name FROM settings WHERE id = ?")
            .bind(&memberships[0].0)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(site_name, "Dana's Organization");

        let (default_site_name,): (String,) =
            sqlx::query_as("SELECT site_name FROM settings WHERE id = 'default'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(default_site_name, "Beacon Probes");
    }

    #[tokio::test]
    async fn signup_sets_active_org_cookie_and_carries_it_through_test_client() {
        let app = crate::test_app().await;
        let mut client = app.client();
        let signup = client
            .post_form(
                "/signup",
                "name=Elena+Ops&email=elena@example.com&password=strong-password-1",
            )
            .await;
        signup.assert_redirect("/dashboard");
        assert!(signup
            .cookie(crate::discovered_slabs::_organizations::ORG_COOKIE)
            .is_some());

        client
            .get("/dashboard")
            .await
            .assert_ok()
            .assert_contains("Elena's Organization");
    }

    #[tokio::test]
    async fn rate_limits_repeated_signups_from_same_ip() {
        let app = crate::test_app().await;
        for idx in 0..6 {
            let res = app
                .post_form(
                    "/signup",
                    &format!(
                        "name=User+{idx}&email=user{idx}@example.com&password=strong-password-1"
                    ),
                )
                .await;
            if idx < 5 {
                res.assert_redirect("/dashboard");
            } else {
                res.assert_status(StatusCode::TOO_MANY_REQUESTS);
            }
        }
    }

    #[tokio::test]
    async fn password_length_counts_surrounding_spaces() {
        let app = crate::test_app().await;

        // Seven characters and a trailing space make eight. Trimming would count seven.
        app.post_form(
            "/signup",
            "name=Spacey+Ops&email=spacey@example.com&password=passwor+",
        )
        .await
        .assert_redirect("/dashboard");
        let (hash,): (String,) =
            sqlx::query_as("SELECT password_hash FROM users WHERE email = 'spacey@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(app
            .ctx
            .auth
            .verify_password("passwor ", &hash)
            .await
            .unwrap());
        assert!(!app
            .ctx
            .auth
            .verify_password("passwor", &hash)
            .await
            .unwrap());

        // Seven characters including spaces are still too short.
        app.post_form(
            "/signup",
            "name=Short+Ops&email=short@example.com&password=++abc++",
        )
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    }
}
