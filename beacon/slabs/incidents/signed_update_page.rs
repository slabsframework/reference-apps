use axum::{
    extract::{Path, State},
    http::Uri,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    load_brand, resolve_theme, shell_themed, status_badge, ShellNav,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/incidents/{incident_id}/respond", handle)
        .name("incidents.signed_update_page")
        .summary("Show a signed one-click page from outage emails to post a human update without logging in")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    Path(incident_id): Path<String>,
    uri: Uri,
    jar: CookieJar,
) -> SlabResult<(CookieJar, Markup)> {
    if !ctx.auth.verify_signed_uri(&uri) {
        return Err(SlabError::forbidden(
            "This response link has expired or is invalid. Sign in to post an update.",
        ));
    }
    let raw_uri = uri.to_string();

    let (title, status): (String, String) =
        sqlx::query_as("SELECT title, status FROM status_incidents WHERE id = ?")
            .bind(&incident_id)
            .fetch_optional(ctx.db.reader())
            .await?
            .ok_or_else(|| SlabError::not_found("Incident not found."))?;

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand(&ctx).await;

    let page = shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(None, &raw_uri).section("Incidents"),
        theme,
        "Post incident update",
        flash.as_ref(),
        maud! {
            div class="mx-auto w-full max-w-lg py-6 sm:py-10" {
                section class="card" {
                    header class="space-y-1.5" {
                        div class="flex flex-wrap items-center gap-2" {
                            (status_badge(&status))
                            span class="text-xs text-muted-foreground" { "Quick email response" }
                        }
                        h1 class="text-xl font-semibold tracking-[-0.025em]" { (title) }
                        p { "Post a human update directly to the status page without signing in." }
                    }
                    section {
                        form
                            method="post"
                            action=(raw_uri)
                            class="space-y-4"
                        {
                            div class="space-y-1.5" {
                                label for="respond-status" class="label" { "Status" }
                                select id="respond-status" name="status" class="select w-full" {
                                    option value="down" selected[status == "down"] { "Down" }
                                    option value="degraded" selected[status == "degraded"] { "Degraded" }
                                    option value="resolved" { "Resolved" }
                                }
                            }
                            div class="space-y-1.5" {
                                label for="respond-note" class="label" { "Update note" }
                                textarea
                                    id="respond-note"
                                    name="body_md"
                                    rows="3"
                                    required
                                    autofocus
                                    placeholder="We saw the alert and are rolling back the last deploy now."
                                    class="textarea w-full"
                                {}
                            }
                            button type="submit" class="btn-primary w-full" { "Post update" }
                        }
                    }
                }
            }
        },
    );

    Ok((jar, page))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;
    use std::time::Duration;

    #[tokio::test]
    async fn allows_signed_link_and_rejects_unsigned_link() {
        let app = crate::test_app().await;
        let inc_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'API down', 'api-down', 'major', 'down', 'Failed.', 'fp_s', 1, 'usr_1', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.get(&format!("/incidents/{inc_id}/respond"))
            .await
            .assert_forbidden();

        let signed = app
            .ctx
            .auth
            .sign_url(
                &format!("/incidents/{inc_id}/respond"),
                Duration::from_secs(3600),
            )
            .unwrap();
        app.get(&signed)
            .await
            .assert_ok()
            .assert_contains("Quick email response");
    }
}
