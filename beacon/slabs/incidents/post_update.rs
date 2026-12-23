use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use super::_helpers::{append_incident_update, parse_next_update_minutes, NewIncidentUpdate};
use crate::discovered_slabs::_incident_state::IncidentStatus;

pub fn slab() -> SlabDef {
    SlabDef::post("/incidents/{incident_id}/updates", handle)
        .name("incidents.post_update")
        .summary("Append a new status update to an incident timeline")
}

#[derive(Debug, Deserialize)]
struct PostUpdateInput {
    #[serde(default)]
    status: String,
    #[serde(default)]
    body_md: String,
    #[serde(default)]
    next_update: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    Path(incident_id): Path<String>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<PostUpdateInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("incident_update", &session.user_id, 30, 300)?;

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
    if let Err(err) = v.finish() {
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                &crate::routes::incidents::show_incident(&incident_id),
                &Flash::error("Write a short update note before posting."),
            ));
        }
        return Err(err);
    }

    let author_name: String = sqlx::query_as::<_, (String,)>("SELECT name FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await?
        .map_or_else(|| "Team".to_string(), |(n,)| n);

    append_incident_update(
        &ctx,
        &incident_id,
        NewIncidentUpdate {
            next_status,
            body_md,
            author_name: &author_name,
            user_id: Some(&session.user_id),
            next_update_minutes: parse_next_update_minutes(&input.next_update),
        },
        Some(&headers),
    )
    .await?;

    let msg = if next_status == IncidentStatus::Resolved {
        "Incident marked resolved."
    } else {
        "Update posted to timeline."
    };
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        &crate::routes::incidents::show_incident(&incident_id),
        &Flash::success(msg),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;

    #[tokio::test]
    async fn appends_multiple_updates_without_overwriting_and_emails_on_resolve() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let inc_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at, confirmed_at) \
             VALUES ('sub_1', 'cust@example.test', 1, ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'Checkout outage', 'checkout-outage', 'major', 'down', 'Initial failure', 'fp_2', 1, 'usr_1', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.post_plain_form_with_cookie(
            &format!("/incidents/{inc_id}/updates"),
            &cookie,
            "status=degraded&body_md=Rolling+back+deploy.&next_update=30",
        )
        .await
        .assert_redirect(&format!("/incidents/{inc_id}"));

        let next_update_at = || async {
            sqlx::query_as::<_, (Option<String>,)>(
                "SELECT next_update_at FROM status_incidents WHERE id = ?",
            )
            .bind(&inc_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap()
            .0
        };
        let promised = next_update_at().await.expect("update promises a time");
        assert!(promised > now, "the promised time is ahead of now");

        app.post_plain_form_with_cookie(
            &format!("/incidents/{inc_id}/updates"),
            &cookie,
            "status=resolved&body_md=Rollback+complete+and+traffic+is+healthy.",
        )
        .await
        .assert_redirect(&format!("/incidents/{inc_id}"));

        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM incident_updates WHERE incident_id = ?")
                .bind(&inc_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(count, 2);
        assert_eq!(next_update_at().await, None, "resolving drops the promise");

        let jobs = app.enqueued_jobs().await;
        assert_eq!(jobs.len(), 1);
        assert!(jobs[0].payload_json.contains("resolved after"));
    }
}
