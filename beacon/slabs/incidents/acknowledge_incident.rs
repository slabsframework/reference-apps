use axum::extract::{Path, State};
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    load_brand_for_viewer, resolve_theme, shell_themed, ShellNav,
};
use crate::discovered_slabs::_organizations::load_optional_organization;

pub fn slab() -> SlabDef {
    SlabDef::get("/incidents/{incident_id}/ack", handle)
        .name("incidents.acknowledge")
        .summary("Show a confirmation page to acknowledge an incident via a signed link")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    uri: Uri,
    Path(incident_id): Path<String>,
) -> SlabResult<Response> {
    if !ctx.auth.verify_signed_uri(&uri) {
        return Err(SlabError::forbidden(
            "invalid or expired acknowledgement link",
        ));
    }

    let row: Option<(String, String, Option<String>)> =
        sqlx::query_as("SELECT title, status, acknowledged_at FROM status_incidents WHERE id = ?")
            .bind(&incident_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    let Some((title, status, acknowledged_at)) = row else {
        return Err(SlabError::not_found("incident not found"));
    };
    let is_resolved = status == "resolved";

    let signed_action = uri
        .path_and_query()
        .map(axum::http::uri::PathAndQuery::as_str)
        .unwrap_or(uri.path());
    let session = ctx.auth.optional_session(&jar).await?;
    let current_org = load_optional_organization(&ctx, &jar, session.as_ref()).await;
    let brand = load_brand_for_viewer(&ctx, current_org.as_ref()).await;
    let theme = resolve_theme(&ctx, &jar);
    let incident_href = crate::routes::incidents::show_incident(&incident_id);

    let body = maud! {
        div class="mx-auto max-w-lg" {
            section class="card" {
                header {
                    h1 class="text-xl font-semibold tracking-[-0.025em]" {
                        @if is_resolved {
                            "Incident already resolved"
                        } @else if acknowledged_at.is_some() {
                            "Incident already acknowledged"
                        } @else {
                            "Acknowledge incident"
                        }
                    }
                    p { (title) }
                }
                section class="space-y-4 text-sm" {
                    @if is_resolved {
                        p class="text-muted-foreground" {
                            "This incident is already resolved and no longer needs acknowledgement."
                        }
                        div {
                            a href=(incident_href) class="btn-outline btn-sm" { "View incident" }
                        }
                    } @else if acknowledged_at.is_some() {
                        p class="text-muted-foreground" {
                            "This incident has already been acknowledged."
                        }
                        div {
                            a href=(incident_href) class="btn-outline btn-sm" { "View incident" }
                        }
                    } @else {
                        p class="text-muted-foreground" {
                            "Confirm below to mark this incident as acknowledged and stop escalation alerts."
                        }
                        div class="flex flex-wrap items-center gap-3" {
                            form method="post" action=(signed_action) class="m-0" {
                                button type="submit" class="btn" { "Acknowledge incident" }
                            }
                            a href=(incident_href) class="btn-outline btn-sm" { "View incident" }
                        }
                    }
                }
            }
        }
    };

    Ok(shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(
            session.as_ref(),
            current_org.as_ref(),
            crate::routes::incidents::list_incidents(),
        ),
        theme,
        "Acknowledge incident",
        None,
        body,
    )
    .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use std::time::Duration;

    async fn seed_incident(app: &slabs::test::TestApp) -> String {
        let inc_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();
        let fp = fingerprint(&["incident", "global", "ack-test"]);
        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, \
             fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'Alert Fired', 'alert-fired', 'critical', 'investigating', \
             'Needs acknowledgement', ?, 1, 'usr_1', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&fp)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        inc_id
    }

    #[tokio::test]
    async fn get_renders_confirmation_without_mutating_and_post_acknowledges() {
        let app = crate::test_app().await;
        let inc_id = seed_incident(&app).await;
        let base_path = crate::routes::incidents::acknowledge_incident(&inc_id);

        app.get(&base_path).await.assert_forbidden();
        app.post_plain_form(&base_path, "").await.assert_forbidden();

        let signed = app
            .ctx
            .auth
            .sign_url(&base_path, Duration::from_secs(86_400))
            .unwrap();
        let tampered = format!("{signed}00");
        app.get(&tampered).await.assert_forbidden();
        app.post_plain_form(&tampered, "").await.assert_forbidden();

        // GET renders confirmation form and leaves incident unacknowledged (safe for link scanners)
        app.get(&signed)
            .await
            .assert_ok()
            .assert_contains("Acknowledge incident")
            .assert_contains("method=\"post\"");

        let (ack_before,): (Option<String>,) =
            sqlx::query_as("SELECT acknowledged_at FROM status_incidents WHERE id = ?")
                .bind(&inc_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(ack_before.is_none());

        // POST executes the acknowledgement
        app.post_plain_form(&signed, "")
            .await
            .assert_status(StatusCode::SEE_OTHER)
            .assert_redirect(&format!("/incidents/{inc_id}"));

        let (ack_at, ack_by): (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT acknowledged_at, acknowledged_by FROM status_incidents WHERE id = ?",
        )
        .bind(&inc_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert!(ack_at.is_some());
        assert_eq!(ack_by.as_deref(), Some("signed_link"));

        app.advance_time(Duration::from_secs(90_000));
        app.get(&signed).await.assert_forbidden();
        app.post_plain_form(&signed, "").await.assert_forbidden();
    }
}
