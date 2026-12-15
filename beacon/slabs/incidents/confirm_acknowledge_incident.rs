use axum::extract::{Path, State};
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use super::_state::{apply, IncidentCommand, IncidentSnapshot, IncidentStatus};
use crate::discovered_slabs::_organizations::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::post("/incidents/{incident_id}/ack", handle)
        .name("incidents.confirm_acknowledge")
        .summary("Acknowledge an incident via a verified HMAC-signed POST request")
        .public()
}

#[derive(Debug, sqlx::FromRow)]
struct AckIncidentRow {
    organization_id: String,
    status: String,
    version: i64,
    acknowledged_at: Option<String>,
    resolved_at: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    uri: Uri,
    Path(incident_id): Path<String>,
) -> SlabResult<Response> {
    if !ctx.auth.verify_signed_uri(&uri) {
        return Err(SlabError::forbidden(
            "invalid or expired acknowledgement link",
        ));
    }

    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;
    let row: Option<AckIncidentRow> = sqlx::query_as(
        "SELECT organization_id, status, version, acknowledged_at, resolved_at \
         FROM status_incidents \
         WHERE id = ?",
    )
    .bind(&incident_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(existing) = row else {
        return Err(SlabError::not_found("incident not found"));
    };

    let current_status = IncidentStatus::parse(&existing.status)
        .ok_or_else(|| SlabError::internal("stored incident has invalid status"))?;
    let current = IncidentSnapshot {
        status: current_status,
        version: existing.version,
        acknowledged: existing.acknowledged_at.is_some(),
        resolved_at_set: existing.resolved_at.is_some(),
        escalated: false,
    };
    let transition = apply(current, IncidentCommand::Acknowledge)
        .map_err(|_| SlabError::conflict("incident was modified concurrently"))?;

    if transition.persist_incident {
        let res = sqlx::query(
            "UPDATE status_incidents \
             SET acknowledged_at = ?, \
                 acknowledged_by = 'signed_link', \
                 version = ?, \
                 updated_at = ? \
             WHERE id = ? AND version = ?",
        )
        .bind(&now)
        .bind(transition.next.version)
        .bind(&now)
        .bind(&incident_id)
        .bind(existing.version)
        .execute(&mut *tx)
        .await?;

        if res.rows_affected() == 0 {
            return Err(SlabError::conflict("incident was modified concurrently"));
        }
    }

    tx.commit().await?;

    if transition.persist_incident {
        if let Err(err) = ctx
            .scoped(&existing.organization_id)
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
    }

    let flash = if !current_status.is_open() {
        Flash::info("Incident is already resolved.")
    } else {
        Flash::success("Incident acknowledged.")
    };

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        &crate::routes::incidents::show_incident(&incident_id),
        &flash,
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::{fingerprint, id};
    use std::time::Duration;

    #[tokio::test]
    async fn signed_post_acknowledges_incident_and_rejects_unsigned() {
        let app = crate::test_app().await;
        let inc_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();
        let fp = fingerprint(&["incident", "global", "ack-post-test"]);
        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, \
             fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'Alert Post', 'alert-post', 'major', 'investigating', 'Needs ack', ?, 1, 'usr_1', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&fp)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let base_path = crate::routes::incidents::acknowledge_incident(&inc_id);
        app.post_plain_form(&base_path, "").await.assert_forbidden();

        let signed = app
            .ctx
            .auth
            .sign_url(&base_path, Duration::from_secs(3600))
            .unwrap();
        app.post_plain_form(&signed, "")
            .await
            .assert_redirect(&format!("/incidents/{inc_id}"));

        let (ver_after_first, updated_after_first): (i64, String) =
            sqlx::query_as("SELECT version, updated_at FROM status_incidents WHERE id = ?")
                .bind(&inc_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(ver_after_first, 2);

        // Replaying the signed ack later is a strict no-op: version and updated_at stay unchanged.
        app.advance_time(Duration::from_secs(120));
        app.post_plain_form(&signed, "")
            .await
            .assert_redirect(&format!("/incidents/{inc_id}"));

        let (ver_after_second, updated_after_second): (i64, String) =
            sqlx::query_as("SELECT version, updated_at FROM status_incidents WHERE id = ?")
                .bind(&inc_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(ver_after_second, 2);
        assert_eq!(updated_after_second, updated_after_first);
    }
}
