use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use slabs::{core::AppEnv, prelude::*, webhooks::Webhooks};

const TEST_INBOUND_WEBHOOK_SECRET: &str = "whsec_fizzy_test_inbound_secret";

pub fn slab() -> SlabDef {
    SlabDef::post("/api/webhooks/inbound", handle)
        .name("webhooks.receive_inbound")
        .summary(
            "Verify inbound timestamp-bound HMAC-SHA256 webhook signature, replay window, and transactional idempotency key",
        )
        .skip_csrf()
        .public()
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

fn resolve_inbound_secret(env: AppEnv) -> Option<String> {
    if let Ok(secret) = std::env::var("SLABS_INBOUND_WEBHOOK_SECRET") {
        let trimmed = secret.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if env == AppEnv::Test {
        Some(TEST_INBOUND_WEBHOOK_SECRET.to_string())
    } else {
        None
    }
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> SlabResult<Response> {
    ctx.rate_limit
        .check(&format!("inbound_webhook:ip:{ip}"), 60, 60)?;

    let Some(secret) = resolve_inbound_secret(ctx.config.env) else {
        return Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "service_unavailable",
                "message": "inbound webhooks are not configured"
            })),
        )
            .into_response());
    };

    let timestamp_raw = headers
        .get("x-slabs-timestamp")
        .or_else(|| headers.get("x-webhook-timestamp"))
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| SlabError::unauthorized("missing webhook timestamp header"))?;

    let timestamp: i64 = timestamp_raw
        .trim()
        .parse()
        .map_err(|_| SlabError::unauthorized("invalid webhook timestamp"))?;

    let signature = headers
        .get("x-slabs-signature")
        .or_else(|| headers.get("x-webhook-signature"))
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| SlabError::unauthorized("missing webhook signature header"))?;

    if !Webhooks::verify_signed_timestamped_webhook(
        &secret, timestamp, 300, &body, signature, "sha256=",
    ) {
        return Err(SlabError::unauthorized(
            "invalid or expired webhook signature",
        ));
    }

    let payload: InboundPayload = serde_json::from_slice(&body)
        .map_err(|e| SlabError::bad_request(format!("invalid webhook JSON payload: {e}")))?;

    let event_id = payload.event_id.trim().to_string();
    let event_type = payload.event_type.trim().to_string();
    let mut v = Validate::new();
    v.required("event_id", &event_id)
        .max_len("event_id", &event_id, 128)
        .required("event_type", &event_type)
        .max_len("event_type", &event_type, 128);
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
        )
            .into_response());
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
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::{resolve_inbound_secret, TEST_INBOUND_WEBHOOK_SECRET};
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use chrono::Utc;
    use serde_json::{json, Value};
    use slabs::{core::AppEnv, webhooks::Webhooks};

    #[tokio::test]
    async fn verifies_timestamp_bound_hmac_and_idempotent_replay() {
        let app = crate::test_app().await;
        let secret = std::env::var("SLABS_INBOUND_WEBHOOK_SECRET")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| TEST_INBOUND_WEBHOOK_SECRET.to_string());
        let body = json!({
            "event_id": "evt_ext_123",
            "event_type": "github.issue.opened",
            "data": { "number": 42 }
        })
        .to_string();
        let now_ts = Utc::now().timestamp();
        let now_ts_str = now_ts.to_string();
        let sig = Webhooks::sign_payload(&secret, &format!("{now_ts}.{body}"));

        // First delivery -> processed
        let first = app
            .request(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/webhooks/inbound")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-slabs-timestamp", &now_ts_str)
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
                    .header("x-slabs-timestamp", &now_ts_str)
                    .header("x-slabs-signature", &sig)
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await;
        assert_eq!(replay.status, StatusCode::OK);
        let replay_json: Value = replay.json();
        assert_eq!(replay_json["status"], "duplicate");

        // Tampered timestamp (still inside window) with original signature -> 401
        let shifted_ts = (now_ts + 5).to_string();
        let tampered_ts = app
            .request(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/webhooks/inbound")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-slabs-timestamp", &shifted_ts)
                    .header("x-slabs-signature", &sig)
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await;
        assert_eq!(tampered_ts.status, StatusCode::UNAUTHORIZED);

        // Signature computed over master secret_key instead of inbound secret -> 401
        let master_sig =
            Webhooks::sign_payload(&app.ctx.config.secret_key, &format!("{now_ts}.{body}"));
        let master_key_attempt = app
            .request(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/webhooks/inbound")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-slabs-timestamp", &now_ts_str)
                    .header("x-slabs-signature", &master_sig)
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await;
        assert_eq!(master_key_attempt.status, StatusCode::UNAUTHORIZED);

        // Stale timestamp even with valid signature -> 401
        let stale_ts = now_ts - 600;
        let stale_sig = Webhooks::sign_payload(&secret, &format!("{stale_ts}.{body}"));
        let stale = app
            .request(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/webhooks/inbound")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-slabs-timestamp", stale_ts.to_string())
                    .header("x-slabs-signature", &stale_sig)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await;
        assert_eq!(stale.status, StatusCode::UNAUTHORIZED);

        // Fail-closed in Staging/Production when SLABS_INBOUND_WEBHOOK_SECRET is unset
        if std::env::var("SLABS_INBOUND_WEBHOOK_SECRET").is_err() {
            assert!(resolve_inbound_secret(AppEnv::Staging).is_none());
            assert!(resolve_inbound_secret(AppEnv::Production).is_none());
            assert!(resolve_inbound_secret(AppEnv::Test).is_some());
        }
    }
}
