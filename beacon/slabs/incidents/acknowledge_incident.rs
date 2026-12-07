use axum::extract::{Path, State};
use axum::http::Uri;
use axum::response::Response;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::get("/incidents/{incident_id}/ack", handle)
        .name("incidents.acknowledge")
        .summary("Acknowledge an incident via a time-limited HMAC-signed link")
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

    let row: Option<(String,)> =
        sqlx::query_as("SELECT organization_id FROM status_incidents WHERE id = ?")
            .bind(&incident_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    let Some((organization_id,)) = row else {
        return Err(SlabError::not_found("incident not found"));
    };

    let now = ctx.clock.now_rfc3339();
    let res = sqlx::query(
        "UPDATE status_incidents \
         SET acknowledged_at = COALESCE(acknowledged_at, ?), \
             acknowledged_by = COALESCE(acknowledged_by, 'signed_link'), \
             updated_at = ? \
         WHERE id = ?",
    )
    .bind(&now)
    .bind(&now)
    .bind(&incident_id)
    .execute(ctx.db.writer())
    .await?;

    if res.rows_affected() == 0 {
        return Err(SlabError::not_found("incident not found"));
    }

    if let Err(err) = ctx
        .scoped(&organization_id)
        .cache
        .delete(STATUS_SUMMARY_CACHE_KEY)
        .await
    {
        tracing::warn!(
            error = %err,
            incident_id = %incident_id,
            "failed to invalidate status summary cache"
        );
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        &crate::routes::incidents::show_incident(&incident_id),
        &Flash::success("Incident acknowledged."),
    ))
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
    async fn valid_signed_url_acknowledges_while_unsigned_tampered_and_expired_return_403() {
        let app = crate::test_app().await;
        let inc_id = seed_incident(&app).await;
        let base_path = crate::routes::incidents::acknowledge_incident(&inc_id);

        app.get(&base_path).await.assert_forbidden();

        let signed = app
            .ctx
            .auth
            .sign_url(&base_path, Duration::from_secs(86_400))
            .unwrap();
        let tampered = format!("{signed}00");
        app.get(&tampered).await.assert_forbidden();

        let ok_resp = app.get(&signed).await;
        ok_resp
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
    }
}
