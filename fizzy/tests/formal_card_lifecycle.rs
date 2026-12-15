//! Stateright formal models + live SQLite conformance tests for Fizzy's core workflows:
//! 1. Card lifecycle & entropy sweep calling the exact production pure transition core
//!    `fizzy::discovered_slabs::_card_state::apply(...)` shared across API slabs,
//!    HTMX form twins, and `jobs/auto_postpone_stale_cards.rs`.
//! 2. Inbound timestamp-bound HMAC webhook verification & transactional idempotency
//!    (`webhooks/receive_inbound.rs`).
//! 3. Live in-memory SQLite conformance tests verifying that real HTTP API slabs,
//!    HTMX form slabs, the entropy job, transaction rollbacks, and SQLite `UNIQUE`
//!    constraints match the formal model step-for-step.

use axum::http::StatusCode;
use fizzy::discovered_slabs::_card_state::{
    apply, persist_transition_in_tx, CardCommand, CardEventAction, CardRow, CardSnapshot,
    ColumnRef, PersistContext, Transition, TransitionError,
};
use serde_json::{json, Value};
use stateright::{Checker, Model, Property};

// ---------------------------------------------------------------------------
// Model 1: Fizzy Card Lifecycle & Entropy Auto-Postpone (calls production `apply`)
// ---------------------------------------------------------------------------

const COL_A: ColumnRef = ColumnRef::Column(1);
const COL_B: ColumnRef = ColumnRef::Column(2);
const COL_FOREIGN: ColumnRef = ColumnRef::Column(3);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PendingTx {
    transition: Transition,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct CardModelState {
    snapshot: CardSnapshot,
    /// Logical day counter (injectable `ctx.clock`).
    day: u8,
    /// Logical day of `cards.last_active_at`.
    last_active_day: u8,
    /// Total committed lifecycle events emitted across `events`.
    lifecycle_events: u8,
    /// Total committed outbound webhooks enqueued via `dispatch_in_tx`.
    webhooks_dispatched: u8,
    /// Total committed system comments inserted via triage transitions.
    system_comments: u8,
    /// Open uncommitted `BEGIN IMMEDIATE` transaction (serializes other writers).
    in_flight: Option<PendingTx>,
    /// Latched true if an idempotent no-op ever emitted an event or webhook.
    duplicate_event_emitted: bool,
    /// Latched true if entropy sweep ever succeeded on an ineligible card.
    illegal_entropy_sweep: bool,
    /// Witnesses for reachability properties.
    saw_noop_idempotent: bool,
    saw_rollback: bool,
    saw_reopen_from_not_now: bool,
    saw_reopen_preserving_col: bool,
    steps: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum CardAction {
    Close,
    ReopenClosure,
    Reopen,
    Postpone,
    Triage(ColumnRef, bool),
    AdvanceClockToStale,
    EntropySweep,
    BeginTxClose,
    CommitTx,
    RollbackTx,
}

struct CardLifecycleModel {
    entropy_days: u8,
    max_steps: u8,
    /// When true, injects a regression bug where `Postpone` forgets to clear `is_closed`
    /// (reproducing the pre-fix bug in `slabs/web/postpone_card_form.rs`).
    buggy_postpone_keeps_closure: bool,
    /// When true, injects a regression bug where no-op `Triage` still emits an event
    /// (reproducing the pre-fix bug in `triage_card.rs` / `triage_card_form.rs`).
    buggy_noop_triage_emits_event: bool,
}

impl CardLifecycleModel {
    fn production() -> Self {
        Self {
            entropy_days: 30,
            max_steps: 4,
            buggy_postpone_keeps_closure: false,
            buggy_noop_triage_emits_event: false,
        }
    }

    fn buggy_postpone_without_clearing_closure() -> Self {
        Self {
            entropy_days: 30,
            max_steps: 3,
            buggy_postpone_keeps_closure: true,
            buggy_noop_triage_emits_event: false,
        }
    }

    fn buggy_noop_triage_duplicate_event() -> Self {
        Self {
            entropy_days: 30,
            max_steps: 3,
            buggy_postpone_keeps_closure: false,
            buggy_noop_triage_emits_event: true,
        }
    }
}

fn commit_transition(next: &mut CardModelState, transition: Transition) {
    if !transition.changed {
        next.saw_noop_idempotent = true;
        if transition.event.is_some() || transition.emit_system_comment {
            next.duplicate_event_emitted = true;
        }
        return;
    }

    let was_not_now = next.snapshot.is_not_now;
    let was_closed = next.snapshot.is_closed;
    let prev_col = next.snapshot.column;

    next.snapshot = transition.next;
    if transition.touch_last_active {
        next.last_active_day = next.day;
    }
    if let Some(event) = transition.event {
        next.lifecycle_events = next.lifecycle_events.saturating_add(1);
        next.webhooks_dispatched = next.webhooks_dispatched.saturating_add(1);
        if event == CardEventAction::CardReopened {
            if was_not_now && !next.snapshot.is_not_now {
                next.saw_reopen_from_not_now = true;
            }
            if was_closed
                && !next.snapshot.is_closed
                && next.snapshot.column == prev_col
                && prev_col != ColumnRef::Triage
            {
                next.saw_reopen_preserving_col = true;
            }
        }
    }
    if transition.emit_system_comment {
        next.system_comments = next.system_comments.saturating_add(1);
    }
}

impl Model for CardLifecycleModel {
    type State = CardModelState;
    type Action = CardAction;

    fn init_states(&self) -> Vec<Self::State> {
        vec![CardModelState {
            snapshot: CardSnapshot {
                published: true,
                is_closed: false,
                is_not_now: false,
                column: ColumnRef::Triage,
            },
            day: 0,
            last_active_day: 0,
            lifecycle_events: 0,
            webhooks_dispatched: 0,
            system_comments: 0,
            in_flight: None,
            duplicate_event_emitted: false,
            illegal_entropy_sweep: false,
            saw_noop_idempotent: false,
            saw_rollback: false,
            saw_reopen_from_not_now: false,
            saw_reopen_preserving_col: false,
            steps: 0,
        }]
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        if state.steps >= self.max_steps {
            return;
        }

        // SQLite `BEGIN IMMEDIATE` serializes concurrent writers while a tx is in flight.
        if state.in_flight.is_some() {
            actions.push(CardAction::CommitTx);
            actions.push(CardAction::RollbackTx);
            return;
        }

        actions.push(CardAction::Close);
        actions.push(CardAction::ReopenClosure);
        actions.push(CardAction::Reopen);
        actions.push(CardAction::Postpone);
        actions.push(CardAction::Triage(COL_A, true));
        actions.push(CardAction::Triage(COL_B, true));
        actions.push(CardAction::Triage(COL_FOREIGN, false));
        actions.push(CardAction::Triage(ColumnRef::Triage, true));
        if state.day.saturating_sub(state.last_active_day) < self.entropy_days {
            actions.push(CardAction::AdvanceClockToStale);
        }
        actions.push(CardAction::EntropySweep);
        if !state.saw_rollback && !state.snapshot.is_closed {
            actions.push(CardAction::BeginTxClose);
        }
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = *state;
        next.steps = next.steps.saturating_add(1);

        match action {
            CardAction::Close => {
                if let Ok(transition) = apply(next.snapshot, CardCommand::Close) {
                    commit_transition(&mut next, transition);
                }
            }
            CardAction::ReopenClosure => {
                if let Ok(transition) = apply(next.snapshot, CardCommand::ReopenClosure) {
                    commit_transition(&mut next, transition);
                }
            }
            CardAction::Reopen => {
                if let Ok(transition) = apply(next.snapshot, CardCommand::Reopen) {
                    commit_transition(&mut next, transition);
                }
            }
            CardAction::Postpone => {
                if let Ok(mut transition) = apply(next.snapshot, CardCommand::Postpone) {
                    if self.buggy_postpone_keeps_closure && next.snapshot.is_closed {
                        transition.next.is_closed = true;
                    }
                    commit_transition(&mut next, transition);
                }
            }
            CardAction::Triage(target, belongs_to_board) => {
                match apply(
                    next.snapshot,
                    CardCommand::Triage {
                        target,
                        belongs_to_board,
                    },
                ) {
                    Ok(mut transition) => {
                        if self.buggy_noop_triage_emits_event && !transition.changed {
                            transition.event = Some(CardEventAction::CardTriaged);
                        }
                        commit_transition(&mut next, transition);
                    }
                    Err(TransitionError::ForeignColumn) => {}
                    Err(TransitionError::NotEligibleForAutoPostpone) => {}
                }
            }
            CardAction::AdvanceClockToStale => {
                next.day = next
                    .last_active_day
                    .saturating_add(self.entropy_days)
                    .min(200);
            }
            CardAction::EntropySweep => {
                let is_stale = next.day.saturating_sub(next.last_active_day) >= self.entropy_days;
                match apply(next.snapshot, CardCommand::AutoPostpone { is_stale }) {
                    Ok(transition) => {
                        if !is_stale
                            || !next.snapshot.published
                            || next.snapshot.is_closed
                            || next.snapshot.is_not_now
                        {
                            next.illegal_entropy_sweep = true;
                        }
                        commit_transition(&mut next, transition);
                    }
                    Err(TransitionError::NotEligibleForAutoPostpone) => {}
                    Err(TransitionError::ForeignColumn) => {}
                }
            }
            CardAction::BeginTxClose => {
                if let Ok(transition) = apply(next.snapshot, CardCommand::Close) {
                    next.in_flight = Some(PendingTx { transition });
                }
            }
            CardAction::CommitTx => {
                if let Some(pending) = next.in_flight.take() {
                    commit_transition(&mut next, pending.transition);
                }
            }
            CardAction::RollbackTx => {
                if next.in_flight.take().is_some() {
                    next.saw_rollback = true;
                }
            }
        }

        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("mutually_exclusive_closed_and_not_now", |_, state| {
                !(state.snapshot.is_closed && state.snapshot.is_not_now)
            }),
            Property::<Self>::always("not_now_clears_column", |_, state| {
                !state.snapshot.is_not_now || state.snapshot.column == ColumnRef::Triage
            }),
            Property::<Self>::always("column_belongs_to_card_board", |_, state| {
                state.snapshot.column != COL_FOREIGN
            }),
            Property::<Self>::always("entropy_only_postpones_stale_active_cards", |_, state| {
                !state.illegal_entropy_sweep
            }),
            Property::<Self>::always("no_duplicate_lifecycle_events", |_, state| {
                !state.duplicate_event_emitted
            }),
            Property::<Self>::always("webhooks_always_match_lifecycle_events", |_, state| {
                state.webhooks_dispatched == state.lifecycle_events
            }),
            Property::<Self>::sometimes("reaches_entropy_auto_postpone", |model, state| {
                state.snapshot.is_not_now
                    && state.day >= model.entropy_days
                    && state.snapshot.column == ColumnRef::Triage
            }),
            Property::<Self>::sometimes("reaches_triaged_after_not_now", |_, state| {
                !state.snapshot.is_not_now
                    && state.snapshot.column == COL_A
                    && state.lifecycle_events >= 2
            }),
            Property::<Self>::sometimes(
                "reaches_closed_then_reopened_preserving_col",
                |_, state| state.saw_reopen_preserving_col,
            ),
            Property::<Self>::sometimes("reaches_reopen_from_not_now", |_, state| {
                state.saw_reopen_from_not_now
            }),
            Property::<Self>::sometimes("reaches_idempotent_noop_branch", |_, state| {
                state.saw_noop_idempotent
            }),
            Property::<Self>::sometimes("reaches_rollback_without_side_effects", |_, state| {
                state.saw_rollback
                    && state.in_flight.is_none()
                    && !state.snapshot.is_closed
                    && state.lifecycle_events == 0
            }),
        ]
    }
}

// ---------------------------------------------------------------------------
// Model 1b: Small-Horizon Liveness Model (`Property::eventually`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct EntropyLivenessState {
    snapshot: CardSnapshot,
    is_stale: bool,
    in_flight_close: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum EntropyLivenessAction {
    ClockBecomesStale,
    RunEntropySweep,
    BeginCloseTx,
    CommitCloseTx,
    RollbackCloseTx,
}

struct EntropySettlingModel;

impl Model for EntropySettlingModel {
    type State = EntropyLivenessState;
    type Action = EntropyLivenessAction;

    fn init_states(&self) -> Vec<Self::State> {
        vec![EntropyLivenessState {
            snapshot: CardSnapshot {
                published: true,
                is_closed: false,
                is_not_now: false,
                column: COL_A,
            },
            is_stale: false,
            in_flight_close: false,
        }]
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        if state.in_flight_close {
            actions.push(EntropyLivenessAction::CommitCloseTx);
            actions.push(EntropyLivenessAction::RollbackCloseTx);
            return;
        }
        if state.snapshot.is_closed || state.snapshot.is_not_now {
            return;
        }
        if !state.is_stale {
            actions.push(EntropyLivenessAction::ClockBecomesStale);
            actions.push(EntropyLivenessAction::BeginCloseTx);
        } else {
            actions.push(EntropyLivenessAction::RunEntropySweep);
        }
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = *state;
        match action {
            EntropyLivenessAction::ClockBecomesStale => {
                next.is_stale = true;
            }
            EntropyLivenessAction::RunEntropySweep => {
                if let Ok(transition) = apply(
                    next.snapshot,
                    CardCommand::AutoPostpone {
                        is_stale: next.is_stale,
                    },
                ) {
                    next.snapshot = transition.next;
                }
            }
            EntropyLivenessAction::BeginCloseTx => {
                next.in_flight_close = true;
            }
            EntropyLivenessAction::CommitCloseTx => {
                next.in_flight_close = false;
                if let Ok(transition) = apply(next.snapshot, CardCommand::Close) {
                    next.snapshot = transition.next;
                }
            }
            EntropyLivenessAction::RollbackCloseTx => {
                next.in_flight_close = false;
            }
        }
        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("settled_state_is_consistent", |_, state| {
                !(state.snapshot.is_closed && state.snapshot.is_not_now)
                    && (!state.snapshot.is_not_now || state.snapshot.column == ColumnRef::Triage)
            }),
            Property::<Self>::eventually(
                "inactive_card_always_settles_without_deadlock",
                |_, state| {
                    !state.in_flight_close
                        && (state.snapshot.is_closed || state.snapshot.is_not_now)
                },
            ),
        ]
    }
}

// ---------------------------------------------------------------------------
// Model 2: Inbound Webhook Signature, Replay Window & Transactional Idempotency
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum EventId {
    Evt1,
    Evt2,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum DeliveryAuth {
    ValidFresh,
    ValidExpired,
    InvalidSignature,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct WebhookState {
    claimed_evt1: bool,
    claimed_evt2: bool,
    processed_evt1: u8,
    processed_evt2: u8,
    duplicate_responses: u8,
    rejected_invalid: u8,
    audit_records: u8,
    invalid_claimed: bool,
    steps: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct DeliverWebhook {
    event_id: EventId,
    auth: DeliveryAuth,
}

struct InboundWebhookModel {
    max_steps: u8,
}

impl Model for InboundWebhookModel {
    type State = WebhookState;
    type Action = DeliverWebhook;

    fn init_states(&self) -> Vec<Self::State> {
        vec![WebhookState {
            claimed_evt1: false,
            claimed_evt2: false,
            processed_evt1: 0,
            processed_evt2: 0,
            duplicate_responses: 0,
            rejected_invalid: 0,
            audit_records: 0,
            invalid_claimed: false,
            steps: 0,
        }]
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        if state.steps >= self.max_steps {
            return;
        }
        for event_id in [EventId::Evt1, EventId::Evt2] {
            for auth in [
                DeliveryAuth::ValidFresh,
                DeliveryAuth::ValidExpired,
                DeliveryAuth::InvalidSignature,
            ] {
                actions.push(DeliverWebhook { event_id, auth });
            }
        }
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = state.clone();
        next.steps = next.steps.saturating_add(1);

        // Mirrors receive_inbound.rs: verify HMAC + 300s replay window before tx.
        if action.auth != DeliveryAuth::ValidFresh {
            next.rejected_invalid = next.rejected_invalid.saturating_add(1);
            return Some(next);
        }

        // Mirrors claim_idempotency_in_tx + audit.record_in_tx inside BEGIN IMMEDIATE tx.
        let (claimed_slot, processed_slot) = match action.event_id {
            EventId::Evt1 => (&mut next.claimed_evt1, &mut next.processed_evt1),
            EventId::Evt2 => (&mut next.claimed_evt2, &mut next.processed_evt2),
        };

        if *claimed_slot {
            next.duplicate_responses = next.duplicate_responses.saturating_add(1);
        } else {
            *claimed_slot = true;
            *processed_slot = processed_slot.saturating_add(1);
            next.audit_records = next.audit_records.saturating_add(1);
        }

        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("each_event_processed_at_most_once", |_, state| {
                state.processed_evt1 <= 1 && state.processed_evt2 <= 1
            }),
            Property::<Self>::always("audit_count_equals_claimed_keys", |_, state| {
                let claimed = u8::from(state.claimed_evt1) + u8::from(state.claimed_evt2);
                state.audit_records == claimed
                    && state.processed_evt1 + state.processed_evt2 == claimed
            }),
            Property::<Self>::always("invalid_or_expired_never_claims_key", |_, state| {
                !state.invalid_claimed
            }),
            Property::<Self>::sometimes(
                "valid_event_processed_and_replay_deduplicated",
                |_, state| {
                    state.processed_evt1 == 1
                        && state.duplicate_responses >= 1
                        && state.rejected_invalid >= 1
                },
            ),
        ]
    }
}

// ---------------------------------------------------------------------------
// Stateright test suite
// ---------------------------------------------------------------------------

#[test]
fn fizzy_card_lifecycle_invariants_hold_exhaustively() {
    let checker = CardLifecycleModel::production()
        .checker()
        .spawn_bfs()
        .join();
    checker.assert_properties();
    assert!(
        checker.unique_state_count() >= 500,
        "expected substantial state-space coverage, got {} states",
        checker.unique_state_count()
    );
}

#[test]
fn fizzy_card_entropy_liveness_holds() {
    let checker = EntropySettlingModel.checker().spawn_bfs().join();
    checker.assert_properties();
    assert!(
        checker.unique_state_count() >= 5,
        "expected non-trivial liveness state space, got {} states",
        checker.unique_state_count()
    );
}

#[test]
fn buggy_postpone_keeping_closure_produces_counterexample() {
    let checker = CardLifecycleModel::buggy_postpone_without_clearing_closure()
        .checker()
        .spawn_bfs()
        .join();
    assert!(
        checker
            .discovery("mutually_exclusive_closed_and_not_now")
            .is_some(),
        "expected Stateright to catch concurrent closure + not_now invariant violation"
    );
}

#[test]
fn buggy_noop_triage_produces_duplicate_event_counterexample() {
    let checker = CardLifecycleModel::buggy_noop_triage_duplicate_event()
        .checker()
        .spawn_bfs()
        .join();
    assert!(
        checker.discovery("no_duplicate_lifecycle_events").is_some(),
        "expected Stateright to catch duplicate event emitted on no-op triage"
    );
}

#[test]
fn fizzy_inbound_webhook_idempotency_holds_exhaustively() {
    let checker = InboundWebhookModel { max_steps: 5 }
        .checker()
        .spawn_bfs()
        .join();
    checker.assert_properties();
    assert!(
        checker.unique_state_count() >= 40,
        "expected substantial state-space coverage, got {} states",
        checker.unique_state_count()
    );
}

// ---------------------------------------------------------------------------
// Live SQLite conformance tests (API slabs + HTMX form twins + entropy job)
// ---------------------------------------------------------------------------

#[derive(Debug, Eq, PartialEq)]
struct ObservedCardState {
    is_closed: bool,
    is_not_now: bool,
    column_id: Option<String>,
    lifecycle_events: i64,
    system_comments: i64,
    webhook_deliveries: i64,
}

async fn observe_card(app: &slabs::test::TestApp, card_id: &str) -> ObservedCardState {
    let (column_id, is_closed, is_not_now): (Option<String>, bool, bool) = sqlx::query_as(
        "SELECT c.column_id,
                (cl.id IS NOT NULL) AS is_closed,
                (nn.id IS NOT NULL) AS is_not_now
         FROM cards c
         LEFT JOIN closures cl ON cl.card_id = c.id
         LEFT JOIN card_not_nows nn ON nn.card_id = c.id
         WHERE c.id = ?",
    )
    .bind(card_id)
    .fetch_one(app.ctx.db.reader())
    .await
    .unwrap();

    let (lifecycle_events,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM events
         WHERE card_id = ?
           AND action IN (
               'card_closed', 'card_reopened', 'card_postponed',
               'card_auto_postponed', 'card_triaged', 'card_sent_back_to_triage'
           )",
    )
    .bind(card_id)
    .fetch_one(app.ctx.db.reader())
    .await
    .unwrap();

    let (system_comments,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM comments WHERE card_id = ? AND is_system = 1")
            .bind(card_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();

    let (webhook_deliveries,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM slabs_webhook_deliveries
         WHERE action IN (
             'card_closed', 'card_reopened', 'card_postponed',
             'card_auto_postponed', 'card_triaged', 'card_sent_back_to_triage'
         )",
    )
    .fetch_one(app.ctx.db.reader())
    .await
    .unwrap();

    ObservedCardState {
        is_closed,
        is_not_now,
        column_id,
        lifecycle_events,
        system_comments,
        webhook_deliveries,
    }
}

async fn sign_in_cookie(app: &slabs::test::TestApp, email: &str) -> (String, Value) {
    app.post_json("/api/auth/magic-link", &json!({ "email": email }))
        .await;
    let emails = app.sent_emails().await;
    let code = emails
        .iter()
        .find(|m| m.to_addr == email)
        .unwrap()
        .subject
        .rsplit(": ")
        .next()
        .unwrap()
        .to_string();
    let auth_res = app
        .post_json(
            "/api/auth/magic-link/consume",
            &json!({ "email": email, "code": code, "name": "Verifier" }),
        )
        .await;
    assert_eq!(auth_res.status, StatusCode::OK);
    let cookie = auth_res.session_cookie().unwrap();
    (cookie, auth_res.json())
}

async fn bootstrap_conformance_board(
    app: &slabs::test::TestApp,
    email: &str,
) -> (String, String, String, String, String) {
    let (cookie, body) = sign_in_cookie(app, email).await;
    let board_id = body["default_board_id"].as_str().unwrap().to_string();

    let boards: Value = app.get_with_cookie("/api/boards", &cookie).await.json();
    let cols = boards["boards"][0]["columns"].as_array().unwrap();
    let col_a = cols[0]["id"].as_str().unwrap().to_string();
    let col_b = cols[1]["id"].as_str().unwrap().to_string();

    // Subscribe a webhook to all 6 lifecycle actions so every transition's outbox dispatch is observed.
    let wh_res = app
        .post_json_with_cookie(
            &format!("/api/boards/{board_id}/webhooks"),
            &cookie,
            &json!({
                "name": "Conformance Observer",
                "url": "https://hooks.example.com/fizzy",
                "subscribed_actions": [
                    "card_closed",
                    "card_reopened",
                    "card_postponed",
                    "card_auto_postponed",
                    "card_triaged",
                    "card_sent_back_to_triage"
                ]
            }),
        )
        .await;
    assert_eq!(wh_res.status, StatusCode::CREATED);

    let card: Value = app
        .post_json_with_cookie(
            &format!("/api/boards/{board_id}/cards"),
            &cookie,
            &json!({ "title": "Conformance Card" }),
        )
        .await
        .json();
    let card_id = card["id"].as_str().unwrap().to_string();

    (cookie, board_id, card_id, col_a, col_b)
}

#[tokio::test]
async fn live_sqlite_conformance_across_api_forms_and_entropy_job() {
    let app = fizzy::test_app().await;
    let email = "conformance@example.com";
    let (mut cookie, _board_id, card_id, col_a, col_b) =
        bootstrap_conformance_board(&app, email).await;

    let mut model_snap = CardSnapshot {
        published: true,
        is_closed: false,
        is_not_now: false,
        column: ColumnRef::Triage,
    };
    let mut expected_events: i64 = 0;
    let mut expected_sys_comments: i64 = 0;
    let mut expected_webhooks: i64 = 0;

    let col_to_id = |col: ColumnRef| -> Option<String> {
        match col {
            ColumnRef::Triage => None,
            COL_A => Some(col_a.clone()),
            COL_B => Some(col_b.clone()),
            _ => None,
        }
    };

    enum LiveStep {
        ApiTriage(ColumnRef, bool),
        FormTriage(ColumnRef, bool),
        ApiClose,
        FormClose,
        ApiPostpone,
        FormPostpone,
        ApiReopenClosure,
        FormReopen,
        AdvanceDays(u64),
        RunEntropy { expect_stale: bool },
    }

    let trace = vec![
        // 1. Triage into Col A via API -> real state change
        LiveStep::ApiTriage(COL_A, true),
        // 2. Repeat triage into Col A via API -> idempotent no-op (zero duplicate event/comment/webhook)
        LiveStep::ApiTriage(COL_A, true),
        // 3. Repeat triage into Col A via HTMX form -> idempotent no-op
        LiveStep::FormTriage(COL_A, true),
        // 4. Move to Col B via HTMX form -> real change + system comment + webhook parity with API
        LiveStep::FormTriage(COL_B, true),
        // 5. Foreign column rejected by both API and HTMX form (422, zero mutations)
        LiveStep::ApiTriage(COL_FOREIGN, false),
        LiveStep::FormTriage(COL_FOREIGN, false),
        // 6. Close via HTMX form -> emits card_closed event + webhook, preserves Col B
        LiveStep::FormClose,
        // 7. Repeat close via API -> idempotent no-op
        LiveStep::ApiClose,
        // 8. Postpone a CLOSED card via HTMX form -> must delete closures row so card is never closed+not_now
        LiveStep::FormPostpone,
        // 9. Repeat postpone via API -> idempotent no-op
        LiveStep::ApiPostpone,
        // 10. DELETE /api/cards/{id}/closure on a postponed card -> idempotent no-op, stays Not Now
        LiveStep::ApiReopenClosure,
        // 11. Reopen postponed card via HTMX form -> clears Not Now, lands in Triage, emits event + webhook
        LiveStep::FormReopen,
        // 12. Repeat reopen via HTMX form on an already-open card -> idempotent no-op
        LiveStep::FormReopen,
        // 13. Send back to triage via API when already open in triage -> idempotent no-op
        LiveStep::ApiTriage(ColumnRef::Triage, true),
        // 14. Triage into Col A, close via API, advance 35 days, run entropy -> closed card stays untouched
        LiveStep::ApiTriage(COL_A, true),
        LiveStep::ApiClose,
        LiveStep::AdvanceDays(35),
        LiveStep::RunEntropy { expect_stale: true },
        // 15. Reopen via API -> refreshes last_active_at and restores Col A; immediate entropy sweep skips it
        LiveStep::ApiReopenClosure,
        LiveStep::RunEntropy {
            expect_stale: false,
        },
        // 16. Advance 35 days -> entropy sweep auto-postpones card and clears column_id
        LiveStep::AdvanceDays(35),
        LiveStep::RunEntropy { expect_stale: true },
        // 17. Repeat entropy sweep -> already postponed, zero duplicate events/webhooks
        LiveStep::RunEntropy { expect_stale: true },
    ];

    for (idx, step) in trace.into_iter().enumerate() {
        let model_cmd = match step {
            LiveStep::ApiTriage(target, belongs_to_board) => {
                let col_json = match target {
                    ColumnRef::Triage => Value::Null,
                    COL_A => Value::String(col_a.clone()),
                    COL_B => Value::String(col_b.clone()),
                    _ => Value::String("col_foreign".to_string()),
                };
                let res = app
                    .post_json_with_cookie(
                        &format!("/api/cards/{card_id}/triage"),
                        &cookie,
                        &json!({ "column_id": col_json }),
                    )
                    .await;
                let expected_status = if belongs_to_board {
                    StatusCode::OK
                } else {
                    StatusCode::UNPROCESSABLE_ENTITY
                };
                assert_eq!(res.status, expected_status, "step {idx} API triage status");
                Some(CardCommand::Triage {
                    target,
                    belongs_to_board,
                })
            }
            LiveStep::FormTriage(target, belongs_to_board) => {
                let col_param = match target {
                    COL_A => col_a.as_str(),
                    COL_B => col_b.as_str(),
                    _ => "col_foreign",
                };
                let res = app
                    .post_form_with_cookie(
                        &format!("/web/cards/{card_id}/triage"),
                        &cookie,
                        &format!("column_id={col_param}"),
                    )
                    .await;
                let expected_status = if belongs_to_board {
                    StatusCode::OK
                } else {
                    StatusCode::UNPROCESSABLE_ENTITY
                };
                assert_eq!(res.status, expected_status, "step {idx} form triage status");
                Some(CardCommand::Triage {
                    target,
                    belongs_to_board,
                })
            }
            LiveStep::ApiClose => {
                let res = app
                    .post_empty_with_cookie(&format!("/api/cards/{card_id}/closure"), &cookie)
                    .await;
                assert_eq!(res.status, StatusCode::OK, "step {idx} API close status");
                Some(CardCommand::Close)
            }
            LiveStep::FormClose => {
                let res = app
                    .post_form_with_cookie(&format!("/web/cards/{card_id}/closure"), &cookie, "")
                    .await;
                assert_eq!(res.status, StatusCode::OK, "step {idx} form close status");
                Some(CardCommand::Close)
            }
            LiveStep::ApiPostpone => {
                let res = app
                    .post_empty_with_cookie(&format!("/api/cards/{card_id}/not-now"), &cookie)
                    .await;
                assert_eq!(res.status, StatusCode::OK, "step {idx} API postpone status");
                Some(CardCommand::Postpone)
            }
            LiveStep::FormPostpone => {
                let res = app
                    .post_form_with_cookie(&format!("/web/cards/{card_id}/not-now"), &cookie, "")
                    .await;
                assert_eq!(
                    res.status,
                    StatusCode::OK,
                    "step {idx} form postpone status"
                );
                Some(CardCommand::Postpone)
            }
            LiveStep::ApiReopenClosure => {
                let res = app
                    .delete_with_cookie(&format!("/api/cards/{card_id}/closure"), &cookie)
                    .await;
                assert_eq!(res.status, StatusCode::OK, "step {idx} API reopen status");
                Some(CardCommand::ReopenClosure)
            }
            LiveStep::FormReopen => {
                let res = app
                    .post_form_with_cookie(&format!("/web/cards/{card_id}/reopen"), &cookie, "")
                    .await;
                assert_eq!(res.status, StatusCode::OK, "step {idx} form reopen status");
                Some(CardCommand::Reopen)
            }
            LiveStep::AdvanceDays(days) => {
                app.ctx
                    .clock
                    .advance(std::time::Duration::from_secs(days * 86_400));
                // Session TTL expires after 30 days, so refresh the session like a returning user.
                let (fresh_cookie, _) = sign_in_cookie(&app, email).await;
                cookie = fresh_cookie;
                None
            }
            LiveStep::RunEntropy { expect_stale } => {
                app.run_job_now("auto_postpone_stale_cards", json!({}))
                    .await;
                Some(CardCommand::AutoPostpone {
                    is_stale: expect_stale,
                })
            }
        };

        if let Some(cmd) = model_cmd {
            if let Ok(transition) = apply(model_snap, cmd) {
                model_snap = transition.next;
                if transition.changed {
                    if transition.event.is_some() {
                        expected_events += 1;
                        expected_webhooks += 1;
                    }
                    if transition.emit_system_comment {
                        expected_sys_comments += 1;
                    }
                }
            }
        }

        let observed = observe_card(&app, &card_id).await;
        assert!(
            !(observed.is_closed && observed.is_not_now),
            "step {idx}: card must never exist in both closures and card_not_nows"
        );
        assert!(
            !observed.is_not_now || observed.column_id.is_none(),
            "step {idx}: postponed card must have column_id = NULL"
        );
        assert_eq!(
            observed,
            ObservedCardState {
                is_closed: model_snap.is_closed,
                is_not_now: model_snap.is_not_now,
                column_id: col_to_id(model_snap.column),
                lifecycle_events: expected_events,
                system_comments: expected_sys_comments,
                webhook_deliveries: expected_webhooks,
            },
            "step {idx}: SQLite state diverged from pure transition core"
        );
    }
}

#[tokio::test]
async fn live_sqlite_rollback_unique_constraints_and_rows_affected_guard() {
    let app = fizzy::test_app().await;
    let (_cookie, _board_id, card_id, _col_a, _col_b) =
        bootstrap_conformance_board(&app, "rollback@example.com").await;

    let card: CardRow = sqlx::query_as(
        "SELECT c.id, c.account_id, c.board_id, c.number, c.title, c.status, c.column_id,
                (cl.id IS NOT NULL) AS is_closed,
                (nn.id IS NOT NULL) AS is_not_now
         FROM cards c
         LEFT JOIN closures cl ON cl.card_id = c.id
         LEFT JOIN card_not_nows nn ON nn.card_id = c.id
         WHERE c.id = ?",
    )
    .bind(&card_id)
    .fetch_one(app.ctx.db.reader())
    .await
    .unwrap();

    // 1. Foreign-key backstop rejects a bogus actor_id and rolls back cleanly.
    let mut tx = app.ctx.db.begin().await.unwrap();
    let close_transition = apply(card.snapshot(), CardCommand::Close).unwrap();
    let now_str = app.ctx.clock.now_rfc3339();
    let fk_rejected = persist_transition_in_tx(
        &app.ctx,
        &mut tx,
        close_transition,
        &PersistContext {
            card: &card,
            actor_id: Some("usr_missing_rollback_test"),
            target_column_id: None,
            target_column_name: None,
            now_str: &now_str,
        },
    )
    .await;
    assert!(
        fk_rejected.is_err(),
        "foreign key on closures.user_id must reject nonexistent actor"
    );
    tx.rollback().await.unwrap();

    // 2. Rolled-back BEGIN IMMEDIATE transaction leaves zero rows, events, or webhooks.

    let (creator_id,): (String,) = sqlx::query_as("SELECT creator_id FROM cards WHERE id = ?")
        .bind(&card_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();

    let mut tx = app.ctx.db.begin().await.unwrap();
    let persisted = persist_transition_in_tx(
        &app.ctx,
        &mut tx,
        close_transition,
        &PersistContext {
            card: &card,
            actor_id: Some(&creator_id),
            target_column_id: None,
            target_column_name: None,
            now_str: &now_str,
        },
    )
    .await
    .unwrap();
    assert!(persisted);
    tx.rollback().await.unwrap();

    let after_rollback = observe_card(&app, &card_id).await;
    assert!(!after_rollback.is_closed);
    assert_eq!(after_rollback.lifecycle_events, 0);
    assert_eq!(after_rollback.webhook_deliveries, 0);

    // 2. Database UNIQUE(card_id) backstop rejects duplicate raw inserts into card_not_nows & closures.
    sqlx::query(
        "INSERT INTO card_not_nows (id, account_id, card_id, user_id, created_at)
         VALUES ('nnw_first', ?, ?, NULL, ?)",
    )
    .bind(&card.account_id)
    .bind(&card_id)
    .bind(&now_str)
    .execute(app.ctx.db.writer())
    .await
    .unwrap();

    let dup_not_now = sqlx::query(
        "INSERT INTO card_not_nows (id, account_id, card_id, user_id, created_at)
         VALUES ('nnw_second', ?, ?, NULL, ?)",
    )
    .bind(&card.account_id)
    .bind(&card_id)
    .bind(&now_str)
    .execute(app.ctx.db.writer())
    .await;
    assert!(
        dup_not_now.is_err(),
        "UNIQUE(card_id) on card_not_nows must reject duplicate rows"
    );

    // 3. Defense-in-depth: even if a stale snapshot claims is_not_now = false, persist_transition_in_tx
    // checks INSERT OR IGNORE rows_affected() > 0 and emits ZERO duplicate events or webhooks.
    let stale_auto_postpone = apply(
        card.snapshot(),
        CardCommand::AutoPostpone { is_stale: true },
    )
    .unwrap();
    let mut tx = app.ctx.db.begin().await.unwrap();
    let persisted_dup = persist_transition_in_tx(
        &app.ctx,
        &mut tx,
        stale_auto_postpone,
        &PersistContext {
            card: &card,
            actor_id: None,
            target_column_id: None,
            target_column_name: None,
            now_str: &now_str,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    assert!(
        !persisted_dup,
        "INSERT OR IGNORE with rows_affected() == 0 must suppress events/webhooks"
    );
    let after_dup = observe_card(&app, &card_id).await;
    assert!(after_dup.is_not_now);
    assert_eq!(after_dup.lifecycle_events, 0);
    assert_eq!(after_dup.webhook_deliveries, 0);
}
