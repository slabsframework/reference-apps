use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use slabs::{prelude::*, webhooks::Webhooks};

pub fn slab() -> SlabDef {
    SlabDef::post("/api/webhooks/inbound", handle)
        .name("webhooks.receive_inbound")
        .summary(
            "Verify inbound HMAC-SHA256 webhook signature, replay timestamp window, and transactional idempotency key",
        )
}

#[derive(Debug, Deserialize)]
struct InboundPayload {
    pub event_id: String,
    pub event_type: String,
    #[serde(default)]
    pub data: Value,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub status: String,
    pub event_id: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    body: Bytes,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let timestamp_raw = headers
        .get("x-slabs-timestamp")
        .or_else(|| headers.get("x-webhook-timestamp"))
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| SlabError::unauthorized("missing webhook timestamp header"))?;

    let timestamp: i64 = timestamp_raw
        .trim()
        .parse()
        .map_err(|_| SlabError::unauthorized("invalid webhook timestamp"))?;

    if !Webhooks::verify_timestamp_window(timestamp, 300) {
        return Err(SlabError::unauthorized("webhook timestamp outside window"));
    }

    let signature = headers
        .get("x-slabs-signature")
        .or_else(|| headers.get("x-webhook-signature"))
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| SlabError::unauthorized("missing webhook signature header"))?;

    if !Webhooks::verify_incoming_hmac_sha256(&ctx.config.secret_key, &body, signature, "sha256=") {
        return Err(SlabError::unauthorized("invalid webhook signature"));
    }

    let payload: InboundPayload = serde_json::from_slice(&body)
        .map_err(|e| SlabError::bad_request(format!("invalid webhook JSON payload: {e}")))?;

    let event_id = payload.event_id.trim().to_string();
    let event_type = payload.event_type.trim().to_string();
    let mut v = Validate::new();
    v.required("event_id", &event_id)
        .required("event_type", &event_type);
    v.finish()?;

    let mut tx = ctx.db.begin().await?;
    let claimed = ctx
        .webhooks
        .claim_idempotency_in_tx(&mut tx, "inbound_webhook", &event_id)
        .await?;

    if !claimed {
        tx.commit().await?;
        return Ok((
            StatusCode::OK,
            Json(Output {
                status: "duplicate".to_string(),
                event_id,
            }),
        ));
    }

    ctx.audit
        .record_in_tx(
            &mut tx,
            None,
            &format!("webhook.{event_type}"),
            "inbound_webhook",
            &event_id,
            &payload.data,
        )
        .await?;

    tx.commit().await?;

    Ok((
        StatusCode::OK,
        Json(Output {
            status: "processed".to_string(),
            event_id,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use chrono::Utc;
    use serde_json::{json, Value};
    use slabs::webhooks::Webhooks;

    #[tokio::test]
    async fn verifies_hmac_timestamp_and_idempotent_replay() {
        let app = crate::test_app().await;
        let secret = app.ctx.config.secret_key.clone();
        let body = json!({
            "event_id": "evt_ext_123",
            "event_type": "github.issue.opened",
            "data": { "number": 42 }
        })
        .to_string();
        let sig = Webhooks::sign_payload(&secret, &body);
        let now_ts = Utc::now().timestamp().to_string();

        // First delivery -> processed
        let first = app
            .request(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/webhooks/inbound")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-slabs-timestamp", &now_ts)
                    .header("x-slabs-signature", &sig)
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await;
        assert_eq!(first.status, StatusCode::OK);
        let first_json: Value = first.json();
        assert_eq!(first_json["status"], "processed");

        // Replay -> duplicate
        let replay = app
            .request(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/webhooks/inbound")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-slabs-timestamp", &now_ts)
                    .header("x-slabs-signature", &sig)
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await;
        assert_eq!(replay.status, StatusCode::OK);
        let replay_json: Value = replay.json();
        assert_eq!(replay_json["status"], "duplicate");

        // Invalid signature -> 401
        let bad_sig = app
            .request(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/webhooks/inbound")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-slabs-timestamp", &now_ts)
                    .header("x-slabs-signature", "sha256=deadbeef")
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await;
        assert_eq!(bad_sig.status, StatusCode::UNAUTHORIZED);

        // Stale timestamp -> 401
        let stale_ts = (Utc::now().timestamp() - 600).to_string();
        let stale = app
            .request(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/webhooks/inbound")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-slabs-timestamp", &stale_ts)
                    .header("x-slabs-signature", &sig)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await;
        assert_eq!(stale.status, StatusCode::UNAUTHORIZED);
    }
}
