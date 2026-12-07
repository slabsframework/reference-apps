use axum::{
    extract::State,
    http::Uri,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    load_brand_for_viewer, resolve_theme, shell_themed, ShellNav,
};
use crate::discovered_slabs::_organizations::load_optional_organization;

pub fn slab() -> SlabDef {
    SlabDef::get("/subscribe/unsubscribe", handle)
        .name("subscribers.unsubscribe")
        .summary("Show a confirmation page to unsubscribe from status alerts")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct UnsubQuery {
    pub id: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    uri: Uri,
    jar: CookieJar,
    SlabQuery(q): SlabQuery<UnsubQuery>,
) -> SlabResult<Response> {
    if !ctx.auth.verify_signed_uri(&uri) {
        return Err(SlabError::forbidden("invalid or expired unsubscribe link"));
    }

    let existing: Option<(String,)> = sqlx::query_as("SELECT email FROM subscribers WHERE id = ?")
        .bind(&q.id)
        .fetch_optional(ctx.db.reader())
        .await?;

    let signed_action = uri
        .path_and_query()
        .map(axum::http::uri::PathAndQuery::as_str)
        .unwrap_or(uri.path());
    let session = ctx.auth.optional_session(&jar).await?;
    let current_org = load_optional_organization(&ctx, &jar, session.as_ref()).await;
    let brand = load_brand_for_viewer(&ctx, current_org.as_ref()).await;
    let theme = resolve_theme(&ctx, &jar);
    let status_href = crate::routes::status::show_status();

    let body = maud! {
        div class="mx-auto max-w-lg" {
            section class="card" {
                header {
                    h1 class="text-xl font-semibold tracking-[-0.025em]" {
                        @if existing.is_some() {
                            "Unsubscribe from status alerts"
                        } @else {
                            "Already unsubscribed"
                        }
                    }
                    @if let Some((ref email,)) = existing {
                        p { (email) }
                    }
                }
                section class="space-y-4 text-sm" {
                    @if existing.is_some() {
                        p class="text-muted-foreground" {
                            "Confirm below to stop receiving Beacon Probes status alert emails."
                        }
                        div class="flex flex-wrap items-center gap-3" {
                            form method="post" action=(signed_action) class="m-0" {
                                button type="submit" class="btn-destructive" { "Unsubscribe" }
                            }
                            a href=(status_href) class="btn-outline btn-sm" { "Keep subscription" }
                        }
                    } @else {
                        p class="text-muted-foreground" {
                            "This email address is no longer subscribed to status alerts."
                        }
                        div {
                            a href=(status_href) class="btn-outline btn-sm" { "Open status page" }
                        }
                    }
                }
            }
        }
    };

    Ok(shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(session.as_ref(), current_org.as_ref(), status_href),
        theme,
        "Unsubscribe",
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
    async fn get_renders_confirmation_without_deleting_and_post_unsubscribes() {
        let app = crate::test_app().await;
        let sub_id = id::new("sub");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at, confirmed_at)
             VALUES (?, ?, 1, ?, ?)",
        )
        .bind(&sub_id)
        .bind("unsub@example.com")
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let signed = app
            .ctx
            .auth
            .sign_url(
                &format!("/subscribe/unsubscribe?id={sub_id}"),
                Duration::from_secs(3600),
            )
            .unwrap();

        // Tampered signature returns 403 and preserves subscriber
        let tampered = format!("{signed}x");
        app.get(&tampered).await.assert_forbidden();
        app.post_plain_form(&tampered, "").await.assert_forbidden();

        // GET renders confirmation form and preserves subscriber (safe for mail link prefetchers)
        app.get(&signed)
            .await
            .assert_ok()
            .assert_contains("Unsubscribe")
            .assert_contains("method=\"post\"");

        let still_there: Option<(String,)> =
            sqlx::query_as("SELECT id FROM subscribers WHERE id = ?")
                .bind(&sub_id)
                .fetch_optional(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(still_there.is_some());

        // POST deletes subscriber
        app.post_plain_form(&signed, "")
            .await
            .assert_redirect("/dashboard");

        let removed: Option<(String,)> = sqlx::query_as("SELECT id FROM subscribers WHERE id = ?")
            .bind(&sub_id)
            .fetch_optional(app.ctx.db.reader())
            .await
            .unwrap();
        assert!(removed.is_none());
    }
}
