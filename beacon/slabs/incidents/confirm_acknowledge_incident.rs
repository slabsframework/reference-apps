use axum::extract::{Path, State};
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::post("/incidents/{incident_id}/ack", handle)
        .name("incidents.confirm_acknowledge")
        .summary("Acknowledge an incident via a verified HMAC-signed POST request")
        .public()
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
        &headers,
        jar,
        &crate::routes::incidents::show_incident(&incident_id),
        &Flash::success("Incident acknowledged."),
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
    }
}
