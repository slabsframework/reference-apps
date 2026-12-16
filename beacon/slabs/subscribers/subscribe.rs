use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{flash_toast, icon_check_circle, load_brand};
use crate::discovered_slabs::_subscriptions::enqueue_confirmation_email_in_tx;

pub fn slab() -> SlabDef {
    SlabDef::post("/subscribe", handle)
        .name("subscribers.subscribe")
        .summary("Subscribe an email address to outage and recovery alerts")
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
                        "Enter a valid email address."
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

    let brand = load_brand(&ctx).await;
    let new_id = id::new("sub");
    let now = ctx.clock.now_rfc3339();

    let mut tx = ctx.db.begin().await?;
    let existing: Option<(String, i64)> =
        sqlx::query_as("SELECT id, confirmed FROM subscribers WHERE email = ?")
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
            sqlx::query(
                "INSERT INTO subscribers (id, email, confirmed, created_at, invitation_sent_at) \
                 VALUES (?, ?, 0, ?, ?)",
            )
            .bind(&new_id)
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
            &brand.site_name,
            &sub_id,
            &email,
        )
        .await?;
    }
    tx.commit().await?;

    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(SubscribeOutput {
                status: "pending_confirmation",
                email,
            }),
        )
            .into_response());
    }

    if htmx::is_htmx(&headers) {
        let confirm_fragment = maud! {
            div class="bc-sub-confirm" role="status" aria-live="polite" {
                span class="bc-sub-confirm-icon" aria-hidden="true" {
                    (icon_check_circle("h-4 w-4"))
                }
                div class="text-xs leading-relaxed" {
                    p class="font-semibold text-foreground" { "Check your inbox" }
                    p class="text-muted-foreground" {
                        "We sent a confirmation link to "
                        strong class="text-foreground" { (email) }
                        "."
                    }
                }
            }
            (flash_toast(Some(&Flash::success("Confirmation link sent."))))
        };
        return Ok((StatusCode::OK, confirm_fragment).into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_status(),
        &Flash::success("Check your inbox to confirm your subscription."),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn creates_pending_subscriber_and_enqueues_confirmation_email() {
        let app = crate::test_app().await;

        app.post_plain_form("/subscribe", "email=alerts@example.com")
            .await
            .assert_redirect("/");

        let (confirmed,): (i64,) =
            sqlx::query_as("SELECT confirmed FROM subscribers WHERE email = 'alerts@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(confirmed, 0);
        assert_eq!(app.enqueued_jobs().await.len(), 1);
    }
}
