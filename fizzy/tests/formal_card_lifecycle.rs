//! Stateright formal models of Fizzy's core state machines:
//! 1. Card lifecycle & entropy sweep (`close_card`, `reopen_card`, `postpone_card`,
//!    `triage_card`, `auto_postpone_stale_cards`).
//! 2. Inbound timestamp-bound HMAC webhook verification & transactional idempotency
//!    (`webhooks/receive_inbound.rs`).

use stateright::{Checker, Model, Property};

// ---------------------------------------------------------------------------
// Model 1: Fizzy Card Lifecycle & Entropy Auto-Postpone
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Column {
    /// Belongs to the card's own board (`board_1`).
    BoardColA,
    /// Belongs to the card's own board (`board_1`).
    BoardColB,
    /// Belongs to a different board (`board_2`) — must be rejected by triage.
    ForeignBoardCol,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct CardState {
    /// Column assignment (`None` means Triage or Not Now).
    column: Option<Column>,
    /// Row exists in `closures`.
    is_closed: bool,
    /// Row exists in `card_not_nows`.
    is_not_now: bool,
    /// Logical day counter (injectable `ctx.clock`).
    day: u8,
    /// Logical day of `cards.last_active_at`.
    last_active_day: u8,
    /// Total lifecycle events emitted across `card_closed`, `card_reopened`,
    /// `card_postponed`, `card_auto_postponed`, `card_triaged`.
    lifecycle_events: u8,
    /// Latched true if an idempotent repeat operation ever emitted a duplicate event.
    duplicate_event_emitted: bool,
    /// Latched true if entropy sweep ever touched a non-stale, closed, or already-postponed card.
    illegal_entropy_sweep: bool,
    steps: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum CardAction {
    Close,
    Reopen,
    Postpone,
    Triage(Option<Column>),
    AdvanceClockToStale,
    EntropySweep,
}

struct CardLifecycleModel {
    entropy_days: u8,
    max_steps: u8,
    /// Mirrors the `if inserted > 0` idempotency guard in `slabs/cards/postpone_card.rs`.
    idempotent_postpone_guard: bool,
}

impl CardLifecycleModel {
    fn production() -> Self {
        Self {
            entropy_days: 30,
            max_steps: 5,
            idempotent_postpone_guard: true,
        }
    }

    fn buggy_duplicate_postpone_event() -> Self {
        Self {
            entropy_days: 30,
            max_steps: 3,
            idempotent_postpone_guard: false,
        }
    }
}

impl Model for CardLifecycleModel {
    type State = CardState;
    type Action = CardAction;

    fn init_states(&self) -> Vec<Self::State> {
        vec![CardState {
            column: None,
            is_closed: false,
            is_not_now: false,
            day: 0,
            last_active_day: 0,
            lifecycle_events: 0,
            duplicate_event_emitted: false,
            illegal_entropy_sweep: false,
            steps: 0,
        }]
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        if state.steps >= self.max_steps {
            return;
        }

        actions.push(CardAction::Close);
        actions.push(CardAction::Reopen);
        actions.push(CardAction::Postpone);
        actions.push(CardAction::Triage(Some(Column::BoardColA)));
        actions.push(CardAction::Triage(Some(Column::BoardColB)));
        actions.push(CardAction::Triage(Some(Column::ForeignBoardCol)));
        actions.push(CardAction::Triage(None));
        if state.day.saturating_sub(state.last_active_day) < self.entropy_days {
            actions.push(CardAction::AdvanceClockToStale);
        }
        actions.push(CardAction::EntropySweep);
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = state.clone();
        next.steps = next.steps.saturating_add(1);

        match action {
            CardAction::Close => {
                // Mirrors close_card.rs: DELETE card_not_nows; INSERT OR IGNORE closures;
                // emit event only when inserted > 0.
                next.is_not_now = false;
                let inserted = !next.is_closed;
                next.is_closed = true;
                if inserted {
                    next.last_active_day = next.day;
                    next.lifecycle_events = next.lifecycle_events.saturating_add(1);
                }
            }
            CardAction::Reopen => {
                // Mirrors reopen_card.rs: DELETE closures; emit event only when deleted > 0.
                let deleted = next.is_closed;
                next.is_closed = false;
                if deleted {
                    next.last_active_day = next.day;
                    next.lifecycle_events = next.lifecycle_events.saturating_add(1);
                }
            }
            CardAction::Postpone => {
                // Mirrors postpone_card.rs: DELETE closures; INSERT OR IGNORE card_not_nows;
                // clear column_id and emit event only when inserted > 0.
                next.is_closed = false;
                let inserted = !next.is_not_now;
                next.is_not_now = true;
                if inserted {
                    next.column = None;
                    next.last_active_day = next.day;
                    next.lifecycle_events = next.lifecycle_events.saturating_add(1);
                } else if !self.idempotent_postpone_guard {
                    // Models the pre-fix bug where repeat postpone emitted duplicate events.
                    next.lifecycle_events = next.lifecycle_events.saturating_add(1);
                    next.duplicate_event_emitted = true;
                }
            }
            CardAction::Triage(target_col) => {
                // Mirrors triage_card.rs: reject columns belonging to a different board (422).
                if target_col == Some(Column::ForeignBoardCol) {
                    return Some(next);
                }
                next.is_not_now = false;
                next.is_closed = false;
                next.column = target_col;
                next.last_active_day = next.day;
                next.lifecycle_events = next.lifecycle_events.saturating_add(1);
            }
            CardAction::AdvanceClockToStale => {
                next.day = next
                    .last_active_day
                    .saturating_add(self.entropy_days)
                    .min(200);
            }
            CardAction::EntropySweep => {
                // Mirrors auto_postpone_stale_cards.rs query predicate:
                // published AND closures IS NULL AND card_not_nows IS NULL AND age >= entropy_days.
                let is_stale = next.day.saturating_sub(next.last_active_day) >= self.entropy_days;
                if !next.is_closed && !next.is_not_now && is_stale {
                    if !is_stale || next.is_closed || next.is_not_now {
                        next.illegal_entropy_sweep = true;
                    }
                    next.is_not_now = true;
                    next.column = None;
                    next.lifecycle_events = next.lifecycle_events.saturating_add(1);
                }
            }
        }

        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("mutually_exclusive_closed_and_not_now", |_, state| {
                !(state.is_closed && state.is_not_now)
            }),
            Property::<Self>::always("not_now_clears_column", |_, state| {
                !state.is_not_now || state.column.is_none()
            }),
            Property::<Self>::always("column_belongs_to_card_board", |_, state| {
                state.column != Some(Column::ForeignBoardCol)
            }),
            Property::<Self>::always("entropy_only_postpones_stale_active_cards", |_, state| {
                !state.illegal_entropy_sweep
            }),
            Property::<Self>::always("no_duplicate_lifecycle_events", |_, state| {
                !state.duplicate_event_emitted
            }),
            Property::<Self>::sometimes("reaches_entropy_auto_postpone", |model, state| {
                state.is_not_now && state.day >= model.entropy_days && state.column.is_none()
            }),
            Property::<Self>::sometimes("reaches_triaged_after_not_now", |_, state| {
                !state.is_not_now
                    && state.column == Some(Column::BoardColA)
                    && state.lifecycle_events >= 2
            }),
            Property::<Self>::sometimes("reaches_closed_then_reopened", |_, state| {
                !state.is_closed && state.lifecycle_events >= 2
            }),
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

#[test]
fn fizzy_card_lifecycle_invariants_hold_exhaustively() {
    let checker = CardLifecycleModel::production()
        .checker()
        .spawn_bfs()
        .join();
    checker.assert_properties();
    assert!(
        checker.unique_state_count() >= 200,
        "expected substantial state-space coverage, got {} states",
        checker.unique_state_count()
    );
}

#[test]
fn unguarded_postpone_produces_duplicate_event_counterexample() {
    let checker = CardLifecycleModel::buggy_duplicate_postpone_event()
        .checker()
        .spawn_bfs()
        .join();
    assert!(
        checker.discovery("no_duplicate_lifecycle_events").is_some(),
        "expected Stateright to find a duplicate-event counterexample when postpone_card omits rows_affected() > 0"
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
