use axum::{
    extract::{
        ws::{rejection::WebSocketUpgradeRejection, WebSocketUpgrade},
        Path, State,
    },
    http::HeaderMap,
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::load_current_organization;

pub fn slab() -> SlabDef {
    SlabDef::get("/ws/incidents/{incident_id}", handle)
        .name("realtime.incident_ws")
        .summary("Join an authenticated incident war-room WebSocket with live presence")
}

async fn handle(
    State(ctx): State<AppCtx>,
    Path(incident_id): Path<String>,
    headers: HeaderMap,
    jar: CookieJar,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;

    if !validate_ws_origin(&headers, &ctx.config.cors_origins) {
        return Err(SlabError::forbidden("invalid WebSocket origin"));
    }

    // slabs:allow-unscoped: current organization membership resolved before the query
    let exists: Option<(String,)> =
        sqlx::query_as("SELECT id FROM status_incidents WHERE id = ? AND organization_id = ?")
            .bind(&incident_id)
            .bind(&org.id)
            .fetch_optional(ctx.db.reader())
            .await?;

    if exists.is_none() {
        return Err(SlabError::not_found("incident not found"));
    }

    let user_row: Option<(String,)> = sqlx::query_as("SELECT name FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await?;
    let name = user_row.map_or_else(|| "Responder".to_string(), |(n,)| n);
    let author_name = name.clone();

    let ws = ws.map_err(|err| SlabError::bad_request(err.to_string()))?;

    Ok(ctx
        .realtime
        .ws_stream(ws, format!("incident:{incident_id}"))
        .presence(
            &session.user_id,
            json!({ "name": name, "role": session.role }),
        )
        .on_text(move |peer, text| {
            let author = author_name.clone();
            async move {
                let trimmed = text.trim();
                if !trimmed.is_empty() && trimmed.len() <= 500 {
                    let _recipients = peer.publish_json(
                        "responder_note",
                        &json!({ "author": author, "note": trimmed }),
                    );
                }
            }
        }))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };
    use slabs::prelude::*;

    #[tokio::test]
    async fn rejects_unauthenticated_and_cross_origin_ws_requests() {
        let app = crate::test_app().await;
        let inc_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, fingerprint, created_by, created_at, updated_at)
             VALUES (?, 'API Latency', 'api-latency', 'major', 'investigating', 'Checking', 'fp_1', 'usr_1', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let uri = format!("/ws/incidents/{inc_id}");

        app.get(&uri).await.assert_unauthorized();

        let cookie = app.acting_as("usr_1", "member").await;
        let bad_origin_req = Request::builder()
            .method(Method::GET)
            .uri(&uri)
            .header(header::COOKIE, &cookie)
            .header(header::HOST, "beacon.example.com")
            .header(header::ORIGIN, "https://evil.example.net")
            .header(header::CONNECTION, "upgrade")
            .header(header::UPGRADE, "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .body(Body::empty())
            .unwrap();
        app.request(bad_origin_req).await.assert_forbidden();
    }
}
