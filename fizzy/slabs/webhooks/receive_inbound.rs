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

fn authentic(secret: &str, timestamp: i64, body: &[u8], signature: &str) -> bool {
    Webhooks::verify_signed_timestamped_webhook(secret, timestamp, 300, body, signature, "sha256=")
}

struct Transition {
    status: &'static str,
    audit_action: Option<String>,
}

// SQLite arbitrates concurrent claims. Only the winning transaction may audit the event.
fn apply(claimed: bool, event_type: &str) -> Transition {
    if claimed {
        Transition {
            status: "processed",
            audit_action: Some(format!("webhook.{event_type}")),
        }
    } else {
        Transition {
            status: "duplicate",
            audit_action: None,
        }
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

    if !authentic(&secret, timestamp, &body, signature) {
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

    let transition = apply(claimed, &event_type);
    if let Some(action) = transition.audit_action {
        ctx.audit
            .record_in_tx(
                &mut tx,
                None,
                &action,
                "inbound_webhook",
                &event_id,
                &payload.data,
            )
            .await?;
    }
    tx.commit().await?;

    Ok((
        StatusCode::OK,
        Json(Output {
            status: transition.status.to_string(),
            event_id,
        }),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::{apply, authentic, resolve_inbound_secret};
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::{json, Value};
    use slabs::{core::AppEnv, test::TestApp, webhooks::Webhooks};
    use stateright::{Checker, Model, Property};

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
        let audit_rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT target_id, action FROM slabs_audit_log WHERE target_type = ? ORDER BY target_id",
        )
        .bind("inbound_webhook")
        .fetch_all(app.ctx.db.reader())
        .await
        .unwrap();
        let audit_targets = audit_rows
            .into_iter()
            .map(|(target, action)| {
                assert_eq!(action, "webhook.github.issue.opened");
                target
            })
            .collect();
        (claims, audit_targets)
    }

    const IDS: [&str; 2] = ["evt_ext_123", "evt_ext_456"];
    const EVENT_TYPE: &str = "github.issue.opened";

    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    enum Attempt {
        Fresh,
        Expired,
        Tampered,
        AuditFailure,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Delivery {
        key: usize,
        attempt: Attempt,
        authenticated: bool,
    }

    fn signed_request(key: usize, attempt: Attempt, now: i64) -> (String, i64, String) {
        let secret = resolve_inbound_secret(AppEnv::Test).unwrap();
        let body = json!({"event_id": IDS[key], "event_type": EVENT_TYPE, "data": {"number": 42}})
            .to_string();
        let timestamp = if attempt == Attempt::Expired {
            now - 600
        } else {
            now
        };
        let signature = Webhooks::sign_payload(&secret, &format!("{timestamp}.{body}"));
        let sent = if attempt == Attempt::Tampered {
            timestamp + 5
        } else {
            timestamp
        };
        (body, sent, signature)
    }

    #[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
    struct Event {
        claimed: bool,
        processed: u8,
        audits: u8,
    }

    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    enum Outcome {
        Unauthorized,
        RolledBack,
        Ok(&'static str),
    }

    #[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
    struct State {
        events: [Event; 2],
        steps: u8,
        last: Option<(Attempt, Outcome)>,
        changed: bool,
        saw_rejection: bool,
        saw_rollback: bool,
    }

    struct WebhookModel {
        deliveries: Vec<Delivery>,
    }

    impl WebhookModel {
        fn new() -> Self {
            // Evaluate the real signature and skew checks once, outside the deterministic search.
            let now = time::OffsetDateTime::now_utc().unix_timestamp();
            let secret = resolve_inbound_secret(AppEnv::Test).unwrap();
            let mut deliveries = Vec::new();
            for key in 0..IDS.len() {
                for attempt in [
                    Attempt::Expired,
                    Attempt::Tampered,
                    Attempt::AuditFailure,
                    Attempt::Fresh,
                ] {
                    let (body, timestamp, signature) = signed_request(key, attempt, now);
                    deliveries.push(Delivery {
                        key,
                        attempt,
                        authenticated: authentic(&secret, timestamp, body.as_bytes(), &signature),
                    });
                }
            }
            Self { deliveries }
        }
    }

    impl Model for WebhookModel {
        type State = State;
        type Action = Delivery;

        fn init_states(&self) -> Vec<State> {
            vec![State::default()]
        }

        fn actions(&self, state: &State, actions: &mut Vec<Delivery>) {
            if state.steps < 5 {
                actions.extend_from_slice(&self.deliveries);
            }
        }

        fn next_state(&self, state: &State, action: Delivery) -> Option<State> {
            // BEGIN IMMEDIATE serializes writers. Explore every order within the key TTL.
            let mut next = *state;
            let event = &mut next.events[action.key];
            let outcome = if !action.authenticated {
                Outcome::Unauthorized
            } else {
                let transition = apply(!event.claimed, EVENT_TYPE);
                if transition.audit_action.is_some() && action.attempt == Attempt::AuditFailure {
                    Outcome::RolledBack
                } else {
                    event.claimed = true;
                    event.processed += u8::from(transition.status == "processed");
                    event.audits += u8::from(transition.audit_action.is_some());
                    Outcome::Ok(transition.status)
                }
            };
            next.last = Some((action.attempt, outcome));
            next.changed = next.events != state.events;
            next.saw_rejection |= outcome == Outcome::Unauthorized;
            next.saw_rollback |= outcome == Outcome::RolledBack;
            next.steps += 1;
            Some(next)
        }

        fn properties(&self) -> Vec<Property<Self>> {
            vec![
                Property::<Self>::always("one processing and audit per claimed key", |_, s| {
                    s.events
                        .iter()
                        .all(|e| e.processed == u8::from(e.claimed) && e.audits == e.processed)
                }),
                Property::<Self>::always(
                    "invalid requests never change either key",
                    |_, s| match s.last {
                        Some((Attempt::Expired | Attempt::Tampered, outcome)) => {
                            outcome == Outcome::Unauthorized && !s.changed
                        }
                        _ => true,
                    },
                ),
                Property::<Self>::always(
                    "only a successful first delivery changes state",
                    |_, s| s.changed == matches!(s.last, Some((_, Outcome::Ok("processed")))),
                ),
                Property::<Self>::sometimes(
                    "reject, roll back, process both keys and deduplicate a replay in one trace",
                    |_, s| {
                        s.saw_rejection
                            && s.saw_rollback
                            && s.events.iter().all(|e| e.claimed)
                            && s.last == Some((Attempt::Fresh, Outcome::Ok("duplicate")))
                    },
                ),
                Property::<Self>::sometimes("invalid signature rejected", |_, s| {
                    s.last == Some((Attempt::Tampered, Outcome::Unauthorized))
                }),
                Property::<Self>::sometimes("expired delivery rejected", |_, s| {
                    s.last == Some((Attempt::Expired, Outcome::Unauthorized))
                }),
                Property::<Self>::sometimes("audit failure rolls back", |_, s| {
                    s.last == Some((Attempt::AuditFailure, Outcome::RolledBack))
                        && s.events == [Event::default(); 2]
                }),
            ]
        }
    }

    #[test]
    fn inbound_webhook_model() {
        let checker = WebhookModel::new().checker().spawn_bfs().join();
        checker.assert_properties();
        let states = checker.unique_state_count();
        assert!(states >= 180, "explored only {states} states");
    }

    async fn check_delivery(
        app: &TestApp,
        model: &WebhookModel,
        state: &mut State,
        action: Delivery,
    ) {
        let (body, timestamp, signature) = signed_request(
            action.key,
            action.attempt,
            app.ctx.clock.now().unix_timestamp(),
        );
        if action.attempt == Attempt::AuditFailure {
            // Fail after the real claim. A leaked key would make the next delivery a duplicate.
            sqlx::query(
                "CREATE TEMP TRIGGER fail_audit BEFORE INSERT ON slabs_audit_log
                 WHEN NEW.target_type = 'inbound_webhook'
                 BEGIN SELECT RAISE(ABORT, 'forced audit failure'); END",
            )
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }
        let response = app
            .request_raw(delivery(&body, timestamp, &signature))
            .await;
        if action.attempt == Attempt::AuditFailure {
            sqlx::query("DROP TRIGGER fail_audit")
                .execute(app.ctx.db.writer())
                .await
                .unwrap();
        }

        *state = model.next_state(state, action).unwrap();
        match state.last.unwrap().1 {
            Outcome::Unauthorized => assert_eq!(response.status, StatusCode::UNAUTHORIZED),
            Outcome::RolledBack => assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR),
            Outcome::Ok(status) => {
                assert_eq!(response.status, StatusCode::OK);
                assert_eq!(
                    response.json::<Value>(),
                    json!({"status":status, "event_id":IDS[action.key]})
                );
            }
        }
        let expected: Vec<_> = IDS
            .iter()
            .zip(state.events)
            .filter(|(_, event)| event.claimed)
            .map(|(id, _)| id.to_string())
            .collect();
        assert_eq!(
            claims_and_audit_targets(app).await,
            (expected.clone(), expected),
            "{action:?}"
        );
    }

    #[tokio::test]
    async fn inbound_webhook_sqlite_conformance() {
        let model = WebhookModel::new();
        // Cover each input from all four committed key sets. Run the first successful
        // claim last so every rejection and rollback is followed by a real retry.
        for claimed in [[false, false], [true, false], [false, true], [true, true]] {
            for key in 0..IDS.len() {
                let app = crate::test_app().await;
                let mut state = State::default();
                for &action in &model.deliveries {
                    if claimed[action.key] && action.attempt == Attempt::Fresh {
                        check_delivery(&app, &model, &mut state, action).await;
                    }
                }
                for &action in model.deliveries.iter().filter(|action| action.key == key) {
                    check_delivery(&app, &model, &mut state, action).await;
                }
            }
        }
    }

    #[tokio::test]
    async fn authenticated_deliveries_claim_each_event_and_audit_it_once() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now().unix_timestamp();
        let (body, _, signature) = signed_request(0, Attempt::Fresh, now);
        let wrong_key_signature =
            Webhooks::sign_payload(&app.ctx.config.secret_key, &format!("{now}.{body}"));
        let rejected = app
            .request_raw(delivery(&body, now, &wrong_key_signature))
            .await;
        assert_eq!(rejected.status, StatusCode::UNAUTHORIZED);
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

        let (body, _, signature) = signed_request(1, Attempt::Fresh, now);
        let response = app.request_raw(delivery(&body, now, &signature)).await;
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
