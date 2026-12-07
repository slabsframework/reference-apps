use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use super::_helpers::{
    invitation_id_from_token, load_invitation, load_optional_organization, Invitation,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/invitations/{token}", handle)
        .name("organizations.show_invitation")
        .summary("Show an organization invitation")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(token): Path<String>,
) -> SlabResult<(CookieJar, Markup)> {
    let invitation = match invitation_id_from_token(&ctx, &token) {
        Ok(invitation_id) => load_invitation(ctx.db.reader(), &invitation_id).await?,
        Err(_) => None,
    };

    let session = ctx.auth.optional_session(&jar).await?;
    let session_email = if let Some(session) = session.as_ref() {
        let row: Option<(String,)> = sqlx::query_as("SELECT email FROM users WHERE id = ?")
            .bind(&session.user_id)
            .fetch_optional(ctx.db.reader())
            .await?;
        row.map(|(email,)| email)
    } else {
        None
    };

    let account_exists = if let Some(invitation) = invitation.as_ref() {
        let row: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM users WHERE email = ?")
            .bind(&invitation.email)
            .fetch_optional(ctx.db.reader())
            .await?;
        row.is_some()
    } else {
        false
    };

    let already_member =
        if let (Some(session), Some(invitation)) = (session.as_ref(), invitation.as_ref()) {
            let row: Option<(i64,)> = sqlx::query_as(
                "SELECT 1 FROM organization_members WHERE organization_id = ? AND user_id = ?",
            )
            .bind(&invitation.organization_id)
            .bind(&session.user_id)
            .fetch_optional(ctx.db.reader())
            .await?;
            row.is_some()
        } else {
            false
        };

    let theme = crate::discovered_slabs::_layout::resolve_theme(&ctx, &jar);
    let current_org = load_optional_organization(&ctx, &jar, session.as_ref()).await;
    let brand =
        crate::discovered_slabs::_layout::load_brand_for_viewer(&ctx, current_org.as_ref()).await;
    let seo = crate::discovered_slabs::_seo::PageSeo::private_default(
        format!("Organization invitation · {}", brand.site_name),
        "Accept your organization invitation on Beacon Probes to collaborate on uptime monitors and incident response.".to_string(),
        brand.site_name.clone(),
    );
    let page = crate::discovered_slabs::_layout::shell_themed_with_seo(
        &ctx,
        &brand,
        &crate::discovered_slabs::_layout::ShellNav::new(
            session.as_ref(),
            current_org.as_ref(),
            crate::routes::status::show_status(),
        )
        .section("Invitation"),
        theme,
        &seo,
        None,
        render_invitation(
            invitation.as_ref(),
            session_email.as_deref(),
            already_member,
            account_exists,
            &token,
        ),
    );
    Ok((jar, page))
}

fn render_invitation(
    invitation: Option<&Invitation>,
    session_email: Option<&str>,
    already_member: bool,
    account_exists: bool,
    token: &str,
) -> Markup {
    let Some(invitation) = invitation else {
        return maud! {
            div class="mx-auto max-w-md" {
                section class="card space-y-2" {
                    h1 class="text-xl font-semibold tracking-[-0.025em]" { "Invitation" }
                    p class="text-sm text-muted-foreground" { "This invitation is invalid or expired." }
                }
            }
        };
    };

    maud! {
        div class="mx-auto max-w-md" {
            section class="card space-y-4" {
                header class="space-y-1" {
                    h1 class="text-xl font-semibold tracking-[-0.025em]" {
                        "Join " (invitation.organization_name)
                    }
                    p class="text-sm text-muted-foreground" {
                        "This invitation was sent to " (invitation.email) "."
                    }
                }
                @if invitation.accepted_at.is_some() && !already_member {
                    p class="text-sm text-muted-foreground" { "This invitation has already been used." }
                } @else if session_email.is_some() && session_email != Some(invitation.email.as_str()) {
                    p class="text-sm text-muted-foreground" {
                        "This invitation was sent to a different email address. Sign out and open the link again."
                    }
                } @else if session_email == Some(invitation.email.as_str()) {
                    form method="post" action=(crate::routes::organizations::accept_invitation(token)) {
                        button type="submit" class="btn-primary w-full" { "Join organization" }
                    }
                } @else if account_exists {
                    form method="post" action=(crate::routes::organizations::accept_invitation(token)) class="space-y-4" {
                        div class="space-y-1.5" {
                            label for="password" class="label" { "Password" }
                            input id="password" name="password" type="password" required class="input w-full";
                        }
                        button type="submit" class="btn-primary w-full" { "Join organization" }
                    }
                } @else {
                    form method="post" action=(crate::routes::auth::signup()) class="space-y-4" {
                        input type="hidden" name="invitation" value=(token);
                        input type="hidden" name="email" value=(invitation.email);
                        div class="space-y-1.5" {
                            label for="name" class="label" { "Name" }
                            input id="name" name="name" type="text" required class="input w-full";
                        }
                        div class="space-y-1.5" {
                            label for="email" class="label" { "Email" }
                            input id="email" type="email" readonly value=(invitation.email) class="input w-full";
                        }
                        div class="space-y-1.5" {
                            label for="password" class="label" { "Password" }
                            input id="password" name="password" type="password" required minlength="8" class="input w-full";
                        }
                        button type="submit" class="btn-primary w-full" { "Create account" }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::Value;

    #[tokio::test]
    async fn invitation_page_shows_the_organization_and_rejects_a_bad_token() {
        let app = crate::test_app().await;
        app.get("/invitations/not-a-token")
            .await
            .assert_ok()
            .assert_contains("name=\"robots\" content=\"noindex, nofollow\"")
            .assert_contains("This invitation is invalid or expired.");

        let signup = app
            .post_form(
                "/signup",
                "name=Alice&email=alice@example.com&password=strong-password-1",
            )
            .await;
        let admin_cookie = signup.session_cookie().expect("session cookie");
        sqlx::query("UPDATE users SET email_verified_at = ? WHERE email = 'alice@example.com'")
            .bind(app.ctx.clock.now_rfc3339())
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        app.post_form_with_cookie(
            "/organization/invitations",
            &admin_cookie,
            "email=new-person@example.com",
        )
        .await
        .assert_redirect("/organization");

        let jobs = app.enqueued_jobs().await;
        let invite = jobs
            .iter()
            .find(|job| {
                job.job_name == "send_alert_email" && job.payload_json.contains("Join organization")
            })
            .expect("invite email");
        let payload: Value = serde_json::from_str(&invite.payload_json).unwrap();
        let link = payload["cta_url"].as_str().expect("cta url");
        assert!(link.starts_with("http://127.0.0.1:3000/invitations/"));

        let page = app.get(link).await;
        page.assert_ok()
            .assert_contains("Join Alice's Organization")
            .assert_contains("new-person@example.com")
            .assert_contains("Create account");
        assert_ne!(page.status, StatusCode::UNAUTHORIZED);
    }
}
