use axum::{
    extract::State,
    http::Uri,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{load_brand, resolve_theme, shell_themed, ShellNav};

pub fn slab() -> SlabDef {
    SlabDef::get("/subscribe/confirm", handle)
        .name("subscribers.confirm")
        .summary("Show a confirmation page to activate a status alert subscription")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct ConfirmQuery {
    pub id: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    uri: Uri,
    jar: CookieJar,
    SlabQuery(q): SlabQuery<ConfirmQuery>,
) -> SlabResult<Response> {
    if !ctx.auth.verify_signed_uri(&uri) {
        return Err(SlabError::forbidden(
            "Invalid or expired confirmation link.",
        ));
    }

    let row: Option<(String, i64)> =
        sqlx::query_as("SELECT email, confirmed FROM subscribers WHERE id = ?")
            .bind(&q.id)
            .fetch_optional(ctx.db.reader())
            .await?;
    let Some((email, confirmed)) = row else {
        return Err(SlabError::not_found("Subscription not found."));
    };

    let signed_action = uri
        .path_and_query()
        .map(axum::http::uri::PathAndQuery::as_str)
        .unwrap_or(uri.path());
    let session = ctx.auth.optional_session(&jar).await?;
    let brand = load_brand(&ctx).await;
    let theme = resolve_theme(&ctx, &jar);
    let status_href = crate::routes::status::show_status();

    let body = maud! {
        div class="mx-auto max-w-lg" {
            section class="card" {
                header {
                    h1 class="text-xl font-semibold tracking-[-0.025em]" {
                        @if confirmed != 0 {
                            "Subscription already confirmed"
                        } @else {
                            "Confirm your subscription"
                        }
                    }
                    p { (email) }
                }
                section class="space-y-4 text-sm" {
                    @if confirmed != 0 {
                        p class="text-muted-foreground" {
                            "This email address already receives status emails from " (brand.site_name) "."
                        }
                        div {
                            a href=(status_href) class="btn-outline btn-sm" { "Open status page" }
                        }
                    } @else {
                        p class="text-muted-foreground" {
                            "Confirm below to receive outage and recovery emails from " (brand.site_name) "."
                        }
                        div class="flex flex-wrap items-center gap-3" {
                            form method="post" action=(signed_action) class="m-0" {
                                button type="submit" class="btn" { "Confirm subscription" }
                            }
                            a href=(status_href) class="btn-outline btn-sm" { "Cancel" }
                        }
                    }
                }
            }
        }
    };

    Ok(shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(session.as_ref(), status_href),
        theme,
        "Confirm subscription",
        None,
        body,
    )
    .into_response())
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;
    use std::time::Duration;

    #[tokio::test]
    async fn get_renders_confirmation_without_mutating_and_post_confirms() {
        let app = crate::test_app().await;
        let sub_id = id::new("sub");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at) VALUES (?, 'confirm@example.com', 0, ?)",
        )
        .bind(&sub_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.get(&format!("/subscribe/confirm?id={sub_id}"))
            .await
            .assert_forbidden();

        let signed = app
            .ctx
            .auth
            .sign_url(
                &format!("/subscribe/confirm?id={sub_id}"),
                Duration::from_secs(3600),
            )
            .unwrap();

        app.get(&signed)
            .await
            .assert_ok()
            .assert_contains("Confirm subscription");

        app.post_plain_form(&signed, "").await.assert_redirect("/");

        let (confirmed,): (i64,) = sqlx::query_as("SELECT confirmed FROM subscribers WHERE id = ?")
            .bind(&sub_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(confirmed, 1);
    }
}
