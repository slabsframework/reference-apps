use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{flash_toast, icon_check_circle};
use crate::discovered_slabs::_limits::MAX_SUBSCRIBERS_PER_ORG;
use crate::discovered_slabs::_organizations::DEFAULT_ORGANIZATION_ID;
use crate::discovered_slabs::_subscriptions::enqueue_confirmation_email_in_tx;

pub fn slab() -> SlabDef {
    SlabDef::post("/subscribe", handle)
        .name("subscribers.subscribe")
        .summary("Subscribe an email address to Beacon Probes status alerts")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct SubscribeInput {
    pub email: String,
}

#[derive(Debug, Serialize)]
struct SubscribeOutput {
    status: &'static str,
    email: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<SubscribeInput>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_ascii_lowercase();
    let mut v = Validate::new();
    v.email("email", &email);
    if let Err(err) = v.finish() {
        if htmx::is_htmx(&headers) {
            let err_fragment = maud! {
                div class="space-y-2 w-full" {
                    form
                        method="post"
                        action=(crate::routes::subscribers::subscribe())
                        hx-post=(crate::routes::subscribers::subscribe())
                        hx-target="#subscribe-slot"
                        hx-swap="innerHTML"
                        class="flex flex-col sm:flex-row items-stretch sm:items-center gap-2 w-full"
                    {
                        label for="subscriber-email" class="sr-only" { "Email address" }
                        input
                            id="subscriber-email"
                            type="email"
                            name="email"
                            value=(input.email.trim())
                            autocomplete="email"
                            spellcheck="false"
                            required
                            placeholder="you@company.com"
                            class="input flex-1 min-w-0";
                        button type="submit" class="btn" { "Subscribe" }
                    }
                    p class="text-xs font-medium text-destructive" role="alert" {
                        "Please enter a valid email address."
                    }
                }
            };
            return Ok((StatusCode::UNPROCESSABLE_ENTITY, err_fragment).into_response());
        }
        return Err(err);
    }

    ctx.rate_limit.check_in("subscribe_ip", &ip, 10, 300)?;
    ctx.rate_limit
        .check_in("subscribe_email_short", &email, 1, 300)?;
    ctx.rate_limit
        .check_in("subscribe_email_hour", &email, 2, 3_600)?;

    let new_id = id::new("sub");
    let now = ctx.clock.now_rfc3339();

    let mut tx = ctx.db.begin().await?;
    let existing: Option<(String, i64)> = sqlx::query_as(
        "SELECT id, confirmed FROM subscribers WHERE organization_id = ? AND email = ?",
    )
    .bind(DEFAULT_ORGANIZATION_ID)
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await?;

    let (sub_id, should_email) = match existing {
        Some((id, 1)) => (id, false),
        Some((id, _)) => {
            sqlx::query(
                "UPDATE subscribers SET invitation_sent_at = ? WHERE id = ? AND confirmed = 0",
            )
            .bind(&now)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
            (id, true)
        }
        None => {
            let (subscriber_count,): (i64,) =
                sqlx::query_as("SELECT COUNT(*) FROM subscribers WHERE organization_id = ?")
                    .bind(DEFAULT_ORGANIZATION_ID)
                    .fetch_one(&mut *tx)
                    .await?;
            if subscriber_count >= MAX_SUBSCRIBERS_PER_ORG {
                return Err(SlabError::too_many_requests(
                    300,
                    format!("Beacon Probes status alerts are full at {MAX_SUBSCRIBERS_PER_ORG} subscribers. Try again later."),
                ));
            }
            sqlx::query(
                "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, invitation_sent_at)
                 VALUES (?, ?, ?, 0, ?, ?)",
            )
            .bind(&new_id)
            .bind(DEFAULT_ORGANIZATION_ID)
            .bind(&email)
            .bind(&now)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
            (new_id, true)
        }
    };

    if should_email {
        enqueue_confirmation_email_in_tx(
            &ctx,
            &mut tx,
            &headers,
            DEFAULT_ORGANIZATION_ID,
            &sub_id,
            &email,
        )
        .await?;
    }

    tx.commit().await?;

    if wants_json(&headers) {
        return Ok((
            StatusCode::ACCEPTED,
            Json(SubscribeOutput {
                status: "pending_confirmation",
                email,
            }),
        )
            .into_response());
    }

    if htmx::is_htmx(&headers) {
        let toast = Flash::success(
            "Confirmation email sent. Check your inbox to confirm your subscription.",
        );
        let confirmation = maud! {
            div class="bc-sub-confirm" role="status" aria-live="polite" {
                span class="bc-sub-confirm-icon" aria-hidden="true" {
                    (icon_check_circle("h-4 w-4"))
                }
                div class="space-y-1 min-w-0" {
                    p class="text-xs font-semibold text-foreground" {
                        "Check your inbox to confirm"
                    }
                    p class="text-xs text-muted-foreground leading-relaxed" {
                        "Beacon Probes sent a confirmation link to "
                        strong class="font-medium text-foreground break-all" { (email) }
                        ". Open that link to confirm incident emails."
                    }
                }
            }
            (flash_toast(Some(&toast)))
        };
        return Ok((StatusCode::OK, confirmation).into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_status(),
        &Flash::success("Check your inbox for a confirmation link."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    #[tokio::test]
    async fn subscribes_valid_email_and_enqueues_signed_confirmation_email() {
        let app = crate::test_app().await;

        let res = app
            .post_plain_form("/subscribe", "email=alerts%40example.com")
            .await;
        res.assert_redirect("/dashboard");

        let processed = app.drain_jobs().await;
        assert_eq!(processed, 1);

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, "alerts@example.com");
        assert_eq!(
            emails[0].subject,
            "Confirm your Beacon Probes status subscription"
        );
        assert!(emails[0]
            .text_body
            .contains("http://127.0.0.1:3000/subscribe/confirm?id=sub_"));
        assert!(emails[0].text_body.contains("&sig="));
        assert!(emails[0]
            .text_body
            .contains("http://127.0.0.1:3000/subscribe/unsubscribe?id=sub_"));
        let html = emails[0]
            .html_body
            .as_deref()
            .expect("html_body should be present");
        assert!(html.contains("Confirm subscription"));
        assert!(html.contains("href=\"http://127.0.0.1:3000/subscribe/confirm?id=sub_"));
        assert!(html.contains("href=\"http://127.0.0.1:3000/subscribe/unsubscribe?id=sub_"));
    }

    #[tokio::test]
    async fn rejects_invalid_email_with_422() {
        let app = crate::test_app().await;
        let res = app
            .post_plain_form("/subscribe", "email=not-an-email")
            .await;
        res.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn htmx_subscribe_replaces_form_with_confirmation_and_toast() {
        let app = crate::test_app().await;
        let res = app
            .post_form("/subscribe", "email=reader%40example.com")
            .await;
        res.assert_ok()
            .assert_contains("Check your inbox to confirm")
            .assert_contains("reader@example.com")
            .assert_contains("data-flash-toast");
    }

    #[tokio::test]
    async fn already_confirmed_email_sends_no_duplicate_email_and_rate_limits_repeat_posts() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, confirmed_at)
             VALUES ('sub_existing', 'org_beacon', 'already@example.com', 1, ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.post_plain_form("/subscribe", "email=already%40example.com")
            .await
            .assert_redirect("/dashboard");
        assert!(app.enqueued_jobs().await.is_empty());

        let second = app
            .post_plain_form("/subscribe", "email=already%40example.com")
            .await;
        second.assert_status(StatusCode::TOO_MANY_REQUESTS);
    }
}
