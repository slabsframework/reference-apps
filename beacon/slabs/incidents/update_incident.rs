use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_state::{
    apply, IncidentCommand, IncidentSideEffect, IncidentSnapshot, IncidentStatus,
    IncidentTransitionError, ResolvedAtOp,
};
use crate::discovered_slabs::_organizations::{
    load_current_organization, webhook_scope_for_org, STATUS_REALTIME_TOPIC,
    STATUS_SUMMARY_CACHE_KEY,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/incidents/{incident_id}/edit", handle)
        .name("incidents.update")
        .summary("Update a status incident with optimistic offline locking")
}

#[derive(Debug, Deserialize)]
struct UpdateIncidentInput {
    status: String,
    severity: String,
    body_md: String,
    version: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct ExistingIncidentRow {
    monitor_id: Option<String>,
    status: String,
    version: i64,
    acknowledged_at: Option<String>,
    resolved_at: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    Path(incident_id): Path<String>,
    SlabForm(input): SlabForm<UpdateIncidentInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    ctx.rate_limit
        .check_in("incident_update", &org.id, 30, 300)?;

    let status = input.status.trim().to_ascii_lowercase();
    let severity = input.severity.trim().to_ascii_lowercase();
    let body_md = input.body_md.trim().to_string();

    let mut v = Validate::new();
    v.one_of(
        "status",
        &status,
        &["investigating", "identified", "monitoring", "resolved"],
    );
    v.one_of("severity", &severity, &["minor", "major", "critical"]);
    v.required("body_md", &body_md)
        .min_len("body_md", &body_md, 3)
        .max_len("body_md", &body_md, 10_000);
    v.check("version", input.version >= 1, "must be at least 1");
    v.finish()?;

    let next_status = IncidentStatus::parse(&status)
        .ok_or_else(|| SlabError::bad_request("invalid incident status"))?;

    let now = ctx.clock.now_rfc3339();

    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: current organization membership resolved before the query
    let existing: Option<ExistingIncidentRow> = sqlx::query_as(
        "SELECT monitor_id, status, version, acknowledged_at, resolved_at \
         FROM status_incidents \
         WHERE id = ? AND organization_id = ?",
    )
    .bind(&incident_id)
    .bind(&org.id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(existing) = existing else {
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

    let transition = apply(
        current,
        IncidentCommand::ResponderUpdate {
            next_status,
            expected_version: input.version,
        },
    )
    .map_err(|IncidentTransitionError::VersionConflict { .. }| {
        SlabError::conflict("incident was modified by another responder; reload and retry")
    })?;

    if !current.status.is_open() && next_status.is_open() {
        if let Some(ref mid) = existing.monitor_id {
            let other_open: Option<(String,)> = sqlx::query_as(
                "SELECT id FROM status_incidents \
                 WHERE monitor_id = ? \
                   AND status IN ('investigating', 'identified', 'monitoring') \
                   AND id != ? \
                 LIMIT 1",
            )
            .bind(mid)
            .bind(&incident_id)
            .fetch_optional(&mut *tx)
            .await?;
            if other_open.is_some() {
                return Err(SlabError::conflict(
                    "cannot reopen incident while another incident is already open for this monitor",
                ));
            }
        }
    }

    let next_version = transition.next.version;
    let next_resolved_at = match transition.resolved_at_op {
        ResolvedAtOp::Keep => existing.resolved_at.as_deref(),
        ResolvedAtOp::SetNow => Some(now.as_str()),
        ResolvedAtOp::Clear => None,
    };

    // slabs:allow-unscoped: current organization membership resolved before the query
    let res = sqlx::query(
        "UPDATE status_incidents \
         SET status = ?, \
             severity = ?, \
             body_md = ?, \
             version = ?, \
             resolved_at = ?, \
             updated_at = ? \
         WHERE id = ? AND organization_id = ? AND version = ?",
    )
    .bind(transition.next.status.as_str())
    .bind(&severity)
    .bind(&body_md)
    .bind(next_version)
    .bind(next_resolved_at)
    .bind(&now)
    .bind(&incident_id)
    .bind(&org.id)
    .bind(input.version)
    .execute(&mut *tx)
    .await?;

    if res.rows_affected() == 0 {
        return Err(SlabError::conflict(
            "incident was modified by another responder; reload and retry",
        ));
    }

    let webhook_action = match transition.side_effect {
        Some(IncidentSideEffect::DispatchResolvedWebhook) => "incident.resolved",
        _ => "incident.updated",
    };

    let _deliveries = ctx
        .webhooks
        .dispatch_in_tx(
            &mut tx,
            webhook_scope_for_org(&org.id),
            webhook_action,
            &serde_json::json!({
                "id": incident_id,
                "status": status,
                "severity": severity,
                "version": next_version,
            }),
        )
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "incident.updated",
            "incident",
            &incident_id,
            &serde_json::json!({
                "status": status,
                "severity": severity,
                "version": next_version,
            }),
        )
        .await?;

    tx.commit().await?;

    let scoped = ctx.scoped(&org.id);
    if let Err(err) = scoped.cache.delete(STATUS_SUMMARY_CACHE_KEY).await {
        tracing::warn!(
            error = %err,
            incident_id = %incident_id,
            "failed to invalidate status summary cache"
        );
    }

    let sse_payload = serde_json::json!({
        "kind": "incident",
        "incident_id": incident_id,
        "status": status,
        "severity": severity,
        "version": next_version,
        "updated_at": now,
    })
    .to_string();
    let _sse_subs =
        scoped
            .realtime
            .publish_text(STATUS_REALTIME_TOPIC, "status_update", sse_payload);

    let _ws_subs = ctx.realtime.publish_json(
        &format!("incident:{incident_id}"),
        "incident_updated",
        &serde_json::json!({
            "incident_id": incident_id,
            "status": status,
            "severity": severity,
            "version": next_version,
            "updated_at": now,
        }),
    );

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        &crate::routes::incidents::show_incident(&incident_id),
        &Flash::success("Incident updated."),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    async fn seed_incident(app: &slabs::test::TestApp) -> String {
        let inc_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();
        let fp = fingerprint(&["incident", "global", "latency"]);
        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, \
             fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'Elevated Latency', 'elevated-latency', 'major', 'investigating', \
             'Initial report', ?, 1, 'usr_1', ?, ?)",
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
    async fn optimistic_locking_bumps_version_and_rejects_stale_updates_with_409() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let inc_id = seed_incident(&app).await;

        let ok_resp = app
            .post_plain_form_with_cookie(
                &format!("/incidents/{inc_id}/edit"),
                &cookie,
                "status=resolved&severity=major&body_md=Issue+mitigated+and+verified&version=1",
            )
            .await;
        ok_resp
            .assert_status(StatusCode::SEE_OTHER)
            .assert_redirect(&format!("/incidents/{inc_id}"));

        let (version, status, resolved_at): (i64, String, Option<String>) = sqlx::query_as(
            "SELECT version, status, resolved_at FROM status_incidents WHERE id = ?",
        )
        .bind(&inc_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(version, 2);
        assert_eq!(status, "resolved");
        assert!(resolved_at.is_some());

        let stale_resp = app
            .post_form_with_cookie(
                &format!("/incidents/{inc_id}/edit"),
                &cookie,
                "status=monitoring&severity=minor&body_md=Stale+overwrite&version=1",
            )
            .await;
        stale_resp.assert_status(StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn unknown_incident_returns_404() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        app.post_form_with_cookie(
            "/incidents/inc_missing/edit",
            &cookie,
            "status=identified&severity=minor&body_md=Investigating&version=1",
        )
        .await
        .assert_not_found();
    }

    #[tokio::test]
    async fn editing_already_resolved_incident_does_not_dispatch_duplicate_resolved_webhook() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let inc_id = seed_incident(&app).await;

        app.ctx
            .webhooks
            .register(
                "global",
                "Incident Hook",
                "https://hooks.example.com/incidents",
                &[
                    "incident.resolved".to_string(),
                    "incident.updated".to_string(),
                ],
            )
            .await
            .unwrap();

        app.post_plain_form_with_cookie(
            &format!("/incidents/{inc_id}/edit"),
            &cookie,
            "status=resolved&severity=major&body_md=Initial+resolution&version=1",
        )
        .await
        .assert_status(StatusCode::SEE_OTHER);

        app.post_plain_form_with_cookie(
            &format!("/incidents/{inc_id}/edit"),
            &cookie,
            "status=resolved&severity=minor&body_md=Postmortem+note+added&version=2",
        )
        .await
        .assert_status(StatusCode::SEE_OTHER);

        let (resolved_deliveries,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM slabs_webhook_deliveries WHERE action = 'incident.resolved'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        let (updated_deliveries,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM slabs_webhook_deliveries WHERE action = 'incident.updated'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(resolved_deliveries, 1);
        assert_eq!(updated_deliveries, 1);
    }
}
