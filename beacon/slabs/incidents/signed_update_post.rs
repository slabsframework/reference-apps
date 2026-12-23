use axum::{
    extract::{Path, State},
    http::{HeaderMap, Uri},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::{append_incident_update, parse_next_update_minutes, NewIncidentUpdate};
use crate::discovered_slabs::_incident_state::IncidentStatus;

pub fn slab() -> SlabDef {
    SlabDef::post("/incidents/{incident_id}/respond", handle)
        .name("incidents.signed_update_post")
        .summary("Post an incident timeline update from a signed outage email link")
        .public()
}

#[derive(Debug, Deserialize)]
struct SignedUpdateInput {
    #[serde(default)]
    status: String,
    #[serde(default)]
    body_md: String,
    #[serde(default)]
    next_update: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    Path(incident_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<SignedUpdateInput>,
) -> SlabResult<Response> {
    ctx.rate_limit.check_in("signed_respond_ip", &ip, 20, 300)?;

    if !ctx.auth.verify_signed_uri(&uri) {
        return Err(SlabError::forbidden(
            "This response link has expired or is invalid.",
        ));
    }

    let body_md = input.body_md.trim();
    let Some(next_status) = IncidentStatus::parse(input.status.trim()) else {
        return Err(SlabError::validation(
            "status",
            "must be down, degraded, or resolved",
        ));
    };
    let mut v = Validate::new();
    v.min_len("body_md", body_md, 2)
        .max_len("body_md", body_md, 4_000);
    v.finish()?;

    append_incident_update(
        &ctx,
        &incident_id,
        NewIncidentUpdate {
            next_status,
            body_md,
            author_name: "Team",
            user_id: None,
            next_update_minutes: parse_next_update_minutes(&input.next_update),
        },
        Some(&headers),
    )
    .await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        &crate::routes::incidents::show_incident(&incident_id),
        &Flash::success("Update posted to the status page."),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;
    use std::time::Duration;

    #[tokio::test]
    async fn posts_timeline_update_via_signed_email_link_without_login() {
        let app = crate::test_app().await;
        let inc_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'API down', 'api-down', 'major', 'down', 'Failed.', 'fp_sp', 1, 'usr_1', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let signed = app
            .ctx
            .auth
            .sign_url(
                &format!("/incidents/{inc_id}/respond"),
                Duration::from_secs(3600),
            )
            .unwrap();
        app.post_plain_form(
            &signed,
            "status=degraded&body_md=Rolling+back+the+last+release.",
        )
        .await
        .assert_redirect(&format!("/incidents/{inc_id}"));

        let (status,): (String,) =
            sqlx::query_as("SELECT status FROM status_incidents WHERE id = ?")
                .bind(&inc_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(status, "degraded");
    }
}
