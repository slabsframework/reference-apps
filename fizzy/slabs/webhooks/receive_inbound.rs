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
    use super::resolve_inbound_secret;
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::{json, Value};
    use slabs::{core::AppEnv, test::TestApp, webhooks::Webhooks};

    fn delivery(body: &str, timestamp: i64, signature: &str) -> Request<Body> {
        Request::builder()
            .method(Method::POST)
            .uri("/api/webhooks/inbound")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-slabs-timestamp", timestamp.to_string())
            .header("x-slabs-signature", signature)
            .body(Body::from(body.to_owned()))
            .unwrap()
    }

    async fn claims_and_audit_targets(app: &TestApp) -> (Vec<String>, Vec<String>) {
        let claims = sqlx::query_scalar(
            "SELECT key FROM slabs_idempotency_keys WHERE scope = ? ORDER BY key",
        )
        .bind("inbound_webhook")
        .fetch_all(app.ctx.db.reader())
        .await
        .unwrap();
        let audit_targets = sqlx::query_scalar(
            "SELECT target_id FROM slabs_audit_log WHERE target_type = ? ORDER BY target_id",
        )
        .bind("inbound_webhook")
        .fetch_all(app.ctx.db.reader())
        .await
        .unwrap();
        (claims, audit_targets)
    }

    #[tokio::test]
    async fn authenticated_deliveries_claim_each_event_and_audit_it_once() {
        let app = crate::test_app().await;
        let secret = resolve_inbound_secret(AppEnv::Test).unwrap();
        let body_for_event = |event_id: &str| {
            json!({
                "event_id": event_id,
                "event_type": "github.issue.opened",
                "data": { "number": 42 }
            })
            .to_string()
        };
        let sign = |timestamp: i64, body: &str| {
            Webhooks::sign_payload(&secret, &format!("{timestamp}.{body}"))
        };
        let body = body_for_event("evt_ext_123");
        let now = app.ctx.clock.now().unix_timestamp();
        let signature = sign(now, &body);
        let wrong_key_signature =
            Webhooks::sign_payload(&app.ctx.config.secret_key, &format!("{now}.{body}"));
        let stale = now - 600;

        for (timestamp, rejected_signature) in [
            (now + 5, signature.clone()),
            (now, wrong_key_signature),
            (stale, sign(stale, &body)),
        ] {
            let response = app
                .request_raw(delivery(&body, timestamp, &rejected_signature))
                .await;
            assert_eq!(response.status, StatusCode::UNAUTHORIZED);
        }
        assert_eq!(claims_and_audit_targets(&app).await, (vec![], vec![]));

        // Poll both deliveries before releasing the writer transaction.
        let writer = app.ctx.db.begin().await.unwrap();
        let (first, second, release) = tokio::join!(
            biased;
            app.request_raw(delivery(&body, now, &signature)),
            app.request_raw(delivery(&body, now, &signature)),
            writer.rollback(),
        );
        release.unwrap();
        let mut outcomes = [first, second].map(|response| {
            assert_eq!(response.status, StatusCode::OK);
            let payload: Value = response.json();
            assert_eq!(payload["event_id"], "evt_ext_123");
            payload["status"].as_str().unwrap().to_owned()
        });
        outcomes.sort();
        assert_eq!(outcomes, ["duplicate", "processed"]);

        let body = body_for_event("evt_ext_456");
        let response = app
            .request_raw(delivery(&body, now, &sign(now, &body)))
            .await;
        assert_eq!(response.status, StatusCode::OK);
        let payload: Value = response.json();
        assert_eq!(
            payload,
            json!({ "status": "processed", "event_id": "evt_ext_456" })
        );

        let expected_event_ids = vec!["evt_ext_123".to_owned(), "evt_ext_456".to_owned()];
        assert_eq!(
            claims_and_audit_targets(&app).await,
            (expected_event_ids.clone(), expected_event_ids),
        );
    }

    #[test]
    fn requires_an_inbound_secret_outside_tests() {
        if std::env::var("SLABS_INBOUND_WEBHOOK_SECRET").is_err() {
            assert!(resolve_inbound_secret(AppEnv::Staging).is_none());
            assert!(resolve_inbound_secret(AppEnv::Production).is_none());
            assert!(resolve_inbound_secret(AppEnv::Test).is_some());
        }
    }
}
