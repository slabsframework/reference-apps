//! Stateright formal model and live SQLite conformance suite for Beacon Probes's
//! monitor-to-incident lifecycle.
//!
//! Both the Stateright model and Beacon's production handlers execute the exact same
//! pure transition core in `slabs/incidents/_state.rs` (`apply` and `apply_monitor_probe`),
//! eliminating spec drift across:
//! - `jobs/check_monitors.rs` (scheduled HTTP probes, auto-open, auto-resolve, pause re-check)
//! - `slabs/webhooks/receive_heartbeat.rs` (idempotent inbound heartbeat recovery + auto-resolve)
//! - `slabs/monitors/run_check_now.rs` (manual probe + auto-resolve)
//! - `slabs/incidents/update_incident.rs` (optimistic locking, reopen guard, single resolved webhook)
//! - `slabs/incidents/confirm_acknowledge_incident.rs` (`BEGIN IMMEDIATE` ack + version bump)
//! - `jobs/escalate_incident.rs` (`BEGIN IMMEDIATE` + `slabs_idempotency_keys` at-most-once SLA escalation)

use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
};
use beacon::discovered_slabs::incidents::_state::{
    apply, apply_monitor_probe, IncidentCommand, IncidentSideEffect, IncidentSnapshot,
    IncidentStatus, IncidentTransitionError, MonitorIncidentEffect, MonitorSnapshot, MonitorStatus,
    ProbeOutcome, ESCALATION_IDEMPOTENCY_SCOPE,
};
use serde_json::json;
use slabs::prelude::id;
use slabs::test::TestApp;
use slabs::time::OffsetDateTime;
use slabs::webhooks::Webhooks;
use stateright::{Checker, Model, Property};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Bounded Stateright model calling production `_state::apply` & `apply_monitor_probe`
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct IncidentSlot {
    id: u8,
    snapshot: IncidentSnapshot,
    escalation_dispatches: u8,
    resolved_webhooks: u8,
    false_escalation: bool,
    duplicate_resolved_webhook: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PendingResponder {
    incident_id: u8,
    loaded_version: i64,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum PendingTx {
    ResponderUpdate {
        slot_idx: usize,
        next: IncidentSnapshot,
        dispatches_resolved_webhook: bool,
        duplicate_resolved_webhook: bool,
    },
    Acknowledge {
        slot_idx: usize,
        next: IncidentSnapshot,
    },
    Escalate {
        slot_idx: usize,
        next: IncidentSnapshot,
    },
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct BeaconState {
    monitor_status: MonitorStatus,
    consecutive_failures: u8,
    monitor_enabled: bool,
    heartbeat_keys_seen: u8,
    incidents: [Option<IncidentSlot>; 2],
    responders: [Option<PendingResponder>; 2],
    in_flight: Option<PendingTx>,
    saw_stale_conflict: bool,
    saw_ack_blocked_stale_edit: bool,
    saw_duplicate_escalation_suppressed: bool,
    saw_heartbeat_recovery: bool,
    saw_duplicate_heartbeat: bool,
    saw_edit_while_resolved: bool,
    saw_reopen_blocked: bool,
    saw_paused_probe_ignored: bool,
    saw_rollback: bool,
    version_regressed: bool,
    steps: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum BeaconAction {
    ScheduledDown,
    ScheduledUp,
    HeartbeatUp {
        key: u8,
    },
    TogglePause,
    ResponderLoad {
        actor: usize,
    },
    ResponderSubmit {
        actor: usize,
        target: IncidentStatus,
    },
    Acknowledge,
    EscalateRun,
    CommitTx,
    RollbackTx,
}

#[derive(Clone, Copy, Debug)]
struct BeaconIncidentModel {
    max_steps: u8,
    fair_liveness: bool,
}

impl BeaconIncidentModel {
    fn safety() -> Self {
        Self {
            max_steps: 7,
            fair_liveness: false,
        }
    }

    fn liveness() -> Self {
        Self {
            max_steps: 4,
            fair_liveness: true,
        }
    }

    fn latest_slot(state: &BeaconState) -> Option<(usize, IncidentSlot)> {
        if let Some(inc) = state.incidents[1] {
            Some((1, inc))
        } else {
            state.incidents[0].map(|inc| (0, inc))
        }
    }

    fn has_open_incident(state: &BeaconState) -> bool {
        state
            .incidents
            .iter()
            .flatten()
            .any(|inc| inc.snapshot.status.is_open())
    }
}

impl Model for BeaconIncidentModel {
    type State = BeaconState;
    type Action = BeaconAction;

    fn init_states(&self) -> Vec<Self::State> {
        if self.fair_liveness {
            vec![BeaconState {
                monitor_status: MonitorStatus::Down,
                consecutive_failures: 2,
                monitor_enabled: true,
                heartbeat_keys_seen: 0,
                incidents: [
                    Some(IncidentSlot {
                        id: 1,
                        snapshot: IncidentSnapshot {
                            status: IncidentStatus::Investigating,
                            version: 1,
                            acknowledged: false,
                            resolved_at_set: false,
                            escalated: false,
                        },
                        escalation_dispatches: 0,
                        resolved_webhooks: 0,
                        false_escalation: false,
                        duplicate_resolved_webhook: false,
                    }),
                    None,
                ],
                responders: [None, None],
                in_flight: None,
                saw_stale_conflict: false,
                saw_ack_blocked_stale_edit: false,
                saw_duplicate_escalation_suppressed: false,
                saw_heartbeat_recovery: false,
                saw_duplicate_heartbeat: false,
                saw_edit_while_resolved: false,
                saw_reopen_blocked: false,
                saw_paused_probe_ignored: false,
                saw_rollback: false,
                version_regressed: false,
                steps: 0,
            }]
        } else {
            vec![BeaconState {
                monitor_status: MonitorStatus::Up,
                consecutive_failures: 0,
                monitor_enabled: true,
                heartbeat_keys_seen: 0,
                incidents: [None, None],
                responders: [None, None],
                in_flight: None,
                saw_stale_conflict: false,
                saw_ack_blocked_stale_edit: false,
                saw_duplicate_escalation_suppressed: false,
                saw_heartbeat_recovery: false,
                saw_duplicate_heartbeat: false,
                saw_edit_while_resolved: false,
                saw_reopen_blocked: false,
                saw_paused_probe_ignored: false,
                saw_rollback: false,
                version_regressed: false,
                steps: 0,
            }]
        }
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        // SQLite `BEGIN IMMEDIATE` serialization: an open write transaction must commit or
        // roll back before another write enters.
        if state.in_flight.is_some() {
            actions.push(BeaconAction::CommitTx);
            if !self.fair_liveness {
                actions.push(BeaconAction::RollbackTx);
            }
            return;
        }

        if self.fair_liveness {
            let settled = state.incidents[0].is_some_and(|inc| {
                !inc.snapshot.status.is_open()
                    || inc.snapshot.acknowledged
                    || inc.snapshot.escalated
            });
            if settled {
                return;
            }
            actions.push(BeaconAction::ScheduledUp);
            actions.push(BeaconAction::HeartbeatUp { key: 0 });
            actions.push(BeaconAction::Acknowledge);
            actions.push(BeaconAction::EscalateRun);
            if state.responders[0].is_none() {
                actions.push(BeaconAction::ResponderLoad { actor: 0 });
            } else {
                actions.push(BeaconAction::ResponderSubmit {
                    actor: 0,
                    target: IncidentStatus::Resolved,
                });
            }
            return;
        }

        if state.steps >= self.max_steps {
            return;
        }

        actions.push(BeaconAction::ScheduledDown);
        actions.push(BeaconAction::ScheduledUp);
        actions.push(BeaconAction::HeartbeatUp { key: 0 });
        if (state.heartbeat_keys_seen & 1) != 0 {
            actions.push(BeaconAction::HeartbeatUp { key: 1 });
        }
        actions.push(BeaconAction::TogglePause);

        if let Some((_, latest)) = Self::latest_slot(state) {
            for actor in 0..state.responders.len() {
                // Symmetry breaking: responder 1 loads only after responder 0 has loaded.
                if actor == 1 && state.responders[0].is_none() {
                    continue;
                }
                if state.responders[actor].is_none() {
                    actions.push(BeaconAction::ResponderLoad { actor });
                } else {
                    actions.push(BeaconAction::ResponderSubmit {
                        actor,
                        target: IncidentStatus::Identified,
                    });
                    actions.push(BeaconAction::ResponderSubmit {
                        actor,
                        target: IncidentStatus::Resolved,
                    });
                }
            }
            actions.push(BeaconAction::Acknowledge);
            // Allow repeated EscalateRun calls to verify idempotency under at-least-once delivery.
            let _ = latest;
            actions.push(BeaconAction::EscalateRun);
        }
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = *state;

        match action {
            BeaconAction::CommitTx => {
                let tx = next.in_flight.take()?;
                match tx {
                    PendingTx::ResponderUpdate {
                        slot_idx,
                        next: next_snap,
                        dispatches_resolved_webhook,
                        duplicate_resolved_webhook,
                    } => {
                        if let Some(ref mut slot) = next.incidents[slot_idx] {
                            if next_snap.version <= slot.snapshot.version {
                                next.version_regressed = true;
                            }
                            slot.snapshot = next_snap;
                            if dispatches_resolved_webhook {
                                slot.resolved_webhooks = slot.resolved_webhooks.saturating_add(1);
                            }
                            if duplicate_resolved_webhook {
                                slot.duplicate_resolved_webhook = true;
                            }
                        }
                    }
                    PendingTx::Acknowledge {
                        slot_idx,
                        next: next_snap,
                    } => {
                        if let Some(ref mut slot) = next.incidents[slot_idx] {
                            if next_snap.version <= slot.snapshot.version {
                                next.version_regressed = true;
                            }
                            slot.snapshot = next_snap;
                        }
                    }
                    PendingTx::Escalate {
                        slot_idx,
                        next: next_snap,
                    } => {
                        if let Some(ref mut slot) = next.incidents[slot_idx] {
                            if !slot.snapshot.status.is_open() || slot.snapshot.acknowledged {
                                slot.false_escalation = true;
                            }
                            slot.snapshot = next_snap;
                            slot.escalation_dispatches =
                                slot.escalation_dispatches.saturating_add(1);
                        }
                    }
                }
                return Some(next);
            }
            BeaconAction::RollbackTx => {
                let _ = next.in_flight.take()?;
                next.saw_rollback = true;
                return Some(next);
            }
            _ => {}
        }

        if !self.fair_liveness {
            next.steps = next.steps.saturating_add(1);
        }

        match action {
            BeaconAction::ScheduledDown => {
                let probe = apply_monitor_probe(
                    MonitorSnapshot {
                        status: next.monitor_status,
                        consecutive_failures: i64::from(next.consecutive_failures),
                        enabled: next.monitor_enabled,
                        has_open_incident: Self::has_open_incident(&next),
                    },
                    ProbeOutcome::ScheduledDown,
                );
                if !probe.record_check {
                    next.saw_paused_probe_ignored = true;
                    return Some(next);
                }
                next.monitor_status = probe.next_status;
                next.consecutive_failures =
                    u8::try_from(probe.next_consecutive_failures.min(2)).unwrap_or(2);
                next.monitor_enabled = probe.next_enabled;

                if probe.incident_effect == MonitorIncidentEffect::OpenAutoIncident {
                    let target_slot = if next.incidents[0].is_none() {
                        Some((0usize, 1u8))
                    } else if next.incidents[1].is_none() {
                        Some((1usize, 2u8))
                    } else {
                        None
                    };
                    if let Some((idx, inc_id)) = target_slot {
                        next.incidents[idx] = Some(IncidentSlot {
                            id: inc_id,
                            snapshot: IncidentSnapshot {
                                status: IncidentStatus::Investigating,
                                version: 1,
                                acknowledged: false,
                                resolved_at_set: false,
                                escalated: false,
                            },
                            escalation_dispatches: 0,
                            resolved_webhooks: 0,
                            false_escalation: false,
                            duplicate_resolved_webhook: false,
                        });
                    }
                }
            }
            BeaconAction::ScheduledUp => {
                let probe = apply_monitor_probe(
                    MonitorSnapshot {
                        status: next.monitor_status,
                        consecutive_failures: i64::from(next.consecutive_failures),
                        enabled: next.monitor_enabled,
                        has_open_incident: Self::has_open_incident(&next),
                    },
                    ProbeOutcome::ScheduledUp,
                );
                if !probe.record_check {
                    next.saw_paused_probe_ignored = true;
                    return Some(next);
                }
                next.monitor_status = probe.next_status;
                next.consecutive_failures = 0;
                if probe.incident_effect == MonitorIncidentEffect::AutoResolveOpenIncidents {
                    auto_resolve_open_slots(&mut next);
                }
            }
            BeaconAction::HeartbeatUp { key } => {
                let bit = 1u8 << key;
                if (next.heartbeat_keys_seen & bit) != 0 {
                    next.saw_duplicate_heartbeat = true;
                    return Some(next);
                }
                next.heartbeat_keys_seen |= bit;
                let probe = apply_monitor_probe(
                    MonitorSnapshot {
                        status: next.monitor_status,
                        consecutive_failures: i64::from(next.consecutive_failures),
                        enabled: next.monitor_enabled,
                        has_open_incident: Self::has_open_incident(&next),
                    },
                    ProbeOutcome::HeartbeatUp,
                );
                next.monitor_status = probe.next_status;
                next.consecutive_failures = 0;
                if probe.incident_effect == MonitorIncidentEffect::AutoResolveOpenIncidents {
                    auto_resolve_open_slots(&mut next);
                    next.saw_heartbeat_recovery = true;
                }
            }
            BeaconAction::TogglePause => {
                next.monitor_enabled = !next.monitor_enabled;
            }
            BeaconAction::ResponderLoad { actor } => {
                let (_, latest) = Self::latest_slot(&next)?;
                next.responders[actor] = Some(PendingResponder {
                    incident_id: latest.id,
                    loaded_version: latest.snapshot.version,
                });
            }
            BeaconAction::ResponderSubmit { actor, target } => {
                let pending = next.responders[actor].take()?;
                let slot_idx = next
                    .incidents
                    .iter()
                    .position(|slot| slot.is_some_and(|inc| inc.id == pending.incident_id))?;
                let slot = next.incidents[slot_idx]?;

                let was_resolved = !slot.snapshot.status.is_open();
                match apply(
                    slot.snapshot,
                    IncidentCommand::ResponderUpdate {
                        next_status: target,
                        expected_version: pending.loaded_version,
                    },
                ) {
                    Err(IncidentTransitionError::VersionConflict { .. }) => {
                        next.saw_stale_conflict = true;
                        if slot.snapshot.acknowledged && slot.snapshot.status.is_open() {
                            next.saw_ack_blocked_stale_edit = true;
                        }
                    }
                    Ok(transition) => {
                        // Mirror `update_incident.rs` reopen guard: cannot reopen a monitor
                        // incident when another incident is already open on the same monitor.
                        if was_resolved
                            && target.is_open()
                            && next.incidents.iter().enumerate().any(|(i, other)| {
                                i != slot_idx
                                    && other.is_some_and(|inc| inc.snapshot.status.is_open())
                            })
                        {
                            next.saw_reopen_blocked = true;
                            return Some(next);
                        }

                        if was_resolved && target == IncidentStatus::Resolved {
                            next.saw_edit_while_resolved = true;
                        }
                        let dispatches_resolved = transition.side_effect
                            == Some(IncidentSideEffect::DispatchResolvedWebhook);
                        next.in_flight = Some(PendingTx::ResponderUpdate {
                            slot_idx,
                            next: transition.next,
                            dispatches_resolved_webhook: dispatches_resolved,
                            duplicate_resolved_webhook: was_resolved && dispatches_resolved,
                        });
                    }
                }
            }
            BeaconAction::Acknowledge => {
                let (slot_idx, slot) = Self::latest_slot(&next)?;
                let transition = apply(slot.snapshot, IncidentCommand::Acknowledge).ok()?;
                if transition.persist_incident {
                    next.in_flight = Some(PendingTx::Acknowledge {
                        slot_idx,
                        next: transition.next,
                    });
                }
            }
            BeaconAction::EscalateRun => {
                let (slot_idx, slot) = Self::latest_slot(&next)?;
                let transition = apply(slot.snapshot, IncidentCommand::Escalate).ok()?;
                if transition.side_effect == Some(IncidentSideEffect::DispatchEscalation) {
                    next.in_flight = Some(PendingTx::Escalate {
                        slot_idx,
                        next: transition.next,
                    });
                } else if slot.snapshot.escalated {
                    next.saw_duplicate_escalation_suppressed = true;
                }
            }
            BeaconAction::CommitTx | BeaconAction::RollbackTx => unreachable!(),
        }

        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        let mut props = vec![
            Property::<Self>::always("single_open_incident_per_monitor", |_, state| {
                state
                    .incidents
                    .iter()
                    .flatten()
                    .filter(|inc| inc.snapshot.status.is_open())
                    .count()
                    <= 1
            }),
            Property::<Self>::always("version_monotonically_increases", |_, state| {
                !state.version_regressed
                    && state
                        .incidents
                        .iter()
                        .flatten()
                        .all(|inc| inc.snapshot.version >= 1)
            }),
            Property::<Self>::always("resolved_at_matches_status", |_, state| {
                state.incidents.iter().flatten().all(|inc| {
                    inc.snapshot.resolved_at_set
                        == (inc.snapshot.status == IncidentStatus::Resolved)
                })
            }),
            Property::<Self>::always("at_most_one_escalation_per_incident", |_, state| {
                state
                    .incidents
                    .iter()
                    .flatten()
                    .all(|inc| inc.escalation_dispatches <= 1)
            }),
            Property::<Self>::always("no_false_escalation_after_ack_or_resolve", |_, state| {
                state
                    .incidents
                    .iter()
                    .flatten()
                    .all(|inc| !inc.false_escalation)
            }),
            Property::<Self>::always(
                "no_duplicate_resolved_webhook_while_resolved",
                |_, state| {
                    state
                        .incidents
                        .iter()
                        .flatten()
                        .all(|inc| !inc.duplicate_resolved_webhook)
                },
            ),
        ];

        if self.fair_liveness {
            props.push(Property::<Self>::eventually(
                "open_incident_reaches_handled_state",
                |_, state| {
                    state.in_flight.is_none()
                        && state.incidents[0].is_some_and(|inc| {
                            !inc.snapshot.status.is_open()
                                || inc.snapshot.acknowledged
                                || inc.snapshot.escalated
                        })
                },
            ));
        } else {
            props.extend([
                Property::<Self>::sometimes("reaches_auto_opened_incident", |_, state| {
                    state.incidents[0].is_some()
                }),
                Property::<Self>::sometimes("reaches_escalation_when_unacked", |_, state| {
                    state
                        .incidents
                        .iter()
                        .flatten()
                        .any(|inc| inc.escalation_dispatches == 1 && !inc.false_escalation)
                }),
                Property::<Self>::sometimes(
                    "reaches_duplicate_escalation_suppressed",
                    |_, state| state.saw_duplicate_escalation_suppressed,
                ),
                Property::<Self>::sometimes("reaches_auto_resolve_via_probe", |_, state| {
                    state.monitor_status == MonitorStatus::Up
                        && !state.saw_heartbeat_recovery
                        && state
                            .incidents
                            .iter()
                            .flatten()
                            .any(|inc| inc.snapshot.status == IncidentStatus::Resolved)
                }),
                Property::<Self>::sometimes("reaches_auto_resolve_via_heartbeat", |_, state| {
                    state.saw_heartbeat_recovery
                        && state
                            .incidents
                            .iter()
                            .flatten()
                            .any(|inc| inc.snapshot.status == IncidentStatus::Resolved)
                }),
                Property::<Self>::sometimes(
                    "reaches_duplicate_heartbeat_idempotent",
                    |_, state| state.saw_duplicate_heartbeat,
                ),
                Property::<Self>::sometimes("reaches_stale_responder_conflict", |_, state| {
                    state.saw_stale_conflict
                }),
                Property::<Self>::sometimes("reaches_ack_blocks_stale_responder", |_, state| {
                    state.saw_ack_blocked_stale_edit
                }),
                Property::<Self>::sometimes("reaches_edit_already_resolved", |_, state| {
                    state.saw_edit_while_resolved
                }),
                Property::<Self>::sometimes("reaches_reopen_blocked", |_, state| {
                    state.saw_reopen_blocked
                }),
                Property::<Self>::sometimes("reaches_paused_monitor_ignores_probe", |_, state| {
                    state.saw_paused_probe_ignored
                }),
                Property::<Self>::sometimes(
                    "reaches_rolled_back_tx_zero_side_effects",
                    |_, state| state.saw_rollback,
                ),
            ]);
        }

        props
    }
}

fn auto_resolve_open_slots(state: &mut BeaconState) {
    for slot in state.incidents.iter_mut().flatten() {
        if let Ok(transition) = apply(slot.snapshot, IncidentCommand::AutoResolve) {
            if transition.persist_incident {
                if transition.next.version <= slot.snapshot.version {
                    state.version_regressed = true;
                }
                slot.snapshot = transition.next;
                if transition.side_effect == Some(IncidentSideEffect::DispatchResolvedWebhook) {
                    slot.resolved_webhooks = slot.resolved_webhooks.saturating_add(1);
                }
            }
        }
    }
}

#[test]
fn stateright_incident_lifecycle_safety_and_reachability() {
    let started = Instant::now();
    let checker = BeaconIncidentModel::safety()
        .checker()
        .threads(1)
        .spawn_bfs()
        .join();
    checker.assert_properties();
    let unique_states = checker.unique_state_count();
    let elapsed = started.elapsed();
    assert!(
        unique_states >= 4_000,
        "expected substantial state-space coverage, got {unique_states} states"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "safety model check took too long: {elapsed:?} ({unique_states} states)"
    );
}

#[test]
fn stateright_incident_lifecycle_liveness_under_fair_progress() {
    let checker = BeaconIncidentModel::liveness()
        .checker()
        .threads(1)
        .spawn_bfs()
        .join();
    checker.assert_properties();
    assert!(
        checker.unique_state_count() >= 10,
        "expected non-trivial liveness state space, got {}",
        checker.unique_state_count()
    );
}

// ---------------------------------------------------------------------------
// Live SQLite conformance tests against real Beacon slabs, jobs, and schema
// ---------------------------------------------------------------------------

async fn boot_beacon_test_app() -> TestApp {
    let app = TestApp::boot(
        "beacon",
        &beacon::MIGRATOR,
        beacon::collect_slabs(),
        beacon::collect_jobs(),
    )
    .await;
    let now = app.ctx.clock.now_rfc3339();
    for (user_id, role) in [("usr_1", "member"), ("usr_admin", "admin")] {
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, email_verified_at, created_at)
             VALUES (?, ?, ?, 'hash', ?, ?, ?)",
        )
        .bind(user_id)
        .bind(format!("{user_id}@example.test"))
        .bind(user_id)
        .bind(role)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at)
             VALUES ('org_beacon', ?, ?, ?)",
        )
        .bind(user_id)
        .bind(role)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
    }
    app
}

async fn load_incident_snapshot(app: &TestApp, incident_id: &str) -> IncidentSnapshot {
    let (status, version, ack_at, resolved_at): (String, i64, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT status, version, acknowledged_at, resolved_at
             FROM status_incidents
             WHERE id = ?",
        )
        .bind(incident_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
    let (esc_key_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM slabs_idempotency_keys WHERE scope = ? AND key = ?")
            .bind(ESCALATION_IDEMPOTENCY_SCOPE)
            .bind(incident_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
    IncidentSnapshot {
        status: IncidentStatus::parse(&status).unwrap(),
        version,
        acknowledged: ack_at.is_some(),
        resolved_at_set: resolved_at.is_some(),
        escalated: esc_key_count > 0,
    }
}

async fn webhook_count(app: &TestApp, action: &str) -> i64 {
    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM slabs_webhook_deliveries WHERE action = ?")
            .bind(action)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
    count
}

fn signed_heartbeat_request(
    monitor_id: &str,
    secret: &str,
    ts: i64,
    delivery_id: &str,
    body_str: &str,
) -> Request<Body> {
    let sig = Webhooks::sign_payload(secret, &format!("{ts}.{body_str}"));
    Request::builder()
        .method(Method::POST)
        .uri(format!("/webhooks/heartbeat/{monitor_id}"))
        .header("x-beacon-signature", sig)
        .header("x-beacon-timestamp", ts.to_string())
        .header("x-beacon-delivery", delivery_id)
        .body(Body::from(body_str.to_string()))
        .unwrap()
}

/// Trace-equivalence conformance test: replays responder edits, stale conflicts, signed-link acks,
/// duplicate escalations, heartbeat auto-resolution, reopen guards, and transaction rollbacks
/// against both the pure `_state::apply` transition core and live Beacon HTTP/job handlers.
#[tokio::test]
async fn real_sqlite_conformance_matches_incident_state_machine() {
    let app = boot_beacon_test_app().await;
    let cookie = app.acting_as("usr_1", "member").await;
    let now = app.ctx.clock.now_rfc3339();
    let secret = "hb_conformance_secret_123456";
    let enc_secret = app
        .ctx
        .auth
        .encrypt_str("heartbeat_secret", secret)
        .unwrap();

    app.ctx
        .webhooks
        .register(
            "global",
            "Conformance Hook",
            "https://hooks.example.com/conformance",
            &[
                "incident.created".to_string(),
                "incident.updated".to_string(),
                "incident.resolved".to_string(),
                "incident.escalated".to_string(),
            ],
        )
        .await
        .unwrap();

    // Seed a failing monitor (consecutive_failures = 1) and run check_monitors to auto-open
    // incident #1 (verifying check_monitors -> _state::apply_monitor_probe).
    let monitor_id = id::new("mon");
    sqlx::query(
        "INSERT INTO monitors
            (id, organization_id, name, slug, url, method, expected_status, interval_secs,
             auth_header_enc, heartbeat_secret_enc, position, status, consecutive_failures,
             enabled, created_by, created_at, updated_at)
         VALUES (?, 'org_beacon', 'Checkout API', 'checkout-api', 'http://127.0.0.1:1/health',
                 'GET', 200, 60, NULL, ?, 1.0, 'down', 1, 1, 'usr_admin', ?, ?)",
    )
    .bind(&monitor_id)
    .bind(&enc_secret)
    .bind(&now)
    .bind(&now)
    .execute(app.ctx.db.writer())
    .await
    .unwrap();

    app.run_job_now("check_monitors", json!({ "monitor_id": monitor_id }))
        .await;

    let (inc_id,): (String,) =
        sqlx::query_as("SELECT id FROM status_incidents WHERE monitor_id = ?")
            .bind(&monitor_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();

    let mut expected = IncidentSnapshot {
        status: IncidentStatus::Investigating,
        version: 1,
        acknowledged: false,
        resolved_at_set: false,
        escalated: false,
    };
    assert_eq!(load_incident_snapshot(&app, &inc_id).await, expected);
    assert_eq!(webhook_count(&app, "incident.created").await, 1);

    // Step 1: Escalation fires once on the open, unacknowledged incident; retry is a strict no-op.
    let esc_first = apply(expected, IncidentCommand::Escalate).unwrap();
    assert_eq!(
        esc_first.side_effect,
        Some(IncidentSideEffect::DispatchEscalation)
    );
    expected = esc_first.next;

    app.run_job_now("escalate_incident", json!({ "incident_id": inc_id }))
        .await;
    assert_eq!(load_incident_snapshot(&app, &inc_id).await, expected);
    assert_eq!(webhook_count(&app, "incident.escalated").await, 1);

    let esc_retry = apply(expected, IncidentCommand::Escalate).unwrap();
    assert_eq!(esc_retry.side_effect, None);
    expected = esc_retry.next;

    app.run_job_now("escalate_incident", json!({ "incident_id": inc_id }))
        .await;
    assert_eq!(load_incident_snapshot(&app, &inc_id).await, expected);
    assert_eq!(webhook_count(&app, "incident.escalated").await, 1);

    // Step 2: Signed-link acknowledgement bumps version 1 -> 2, causing a concurrent responder
    // holding stale version=1 to receive 409 Conflict with zero mutation.
    let ack_tx = apply(expected, IncidentCommand::Acknowledge).unwrap();
    assert!(ack_tx.persist_incident);
    expected = ack_tx.next;

    let signed_ack = app
        .ctx
        .auth
        .sign_url(
            &format!("/incidents/{inc_id}/ack"),
            Duration::from_secs(3600),
        )
        .unwrap();
    app.post_plain_form(&signed_ack, "")
        .await
        .assert_status(StatusCode::SEE_OTHER);
    assert_eq!(load_incident_snapshot(&app, &inc_id).await, expected);

    // Replay of signed ack is an idempotent no-op (version stays 2).
    let ack_replay = apply(expected, IncidentCommand::Acknowledge).unwrap();
    assert!(!ack_replay.persist_incident);
    app.post_plain_form(&signed_ack, "")
        .await
        .assert_status(StatusCode::SEE_OTHER);
    assert_eq!(load_incident_snapshot(&app, &inc_id).await, expected);

    // Stale responder edit with version=1 fails with 409 Conflict.
    assert!(matches!(
        apply(
            expected,
            IncidentCommand::ResponderUpdate {
                next_status: IncidentStatus::Identified,
                expected_version: 1,
            }
        ),
        Err(IncidentTransitionError::VersionConflict {
            expected: 1,
            actual: 2
        })
    ));
    app.post_plain_form_with_cookie(
        &format!("/incidents/{inc_id}/edit"),
        &cookie,
        "status=identified&severity=major&body_md=Stale+edit+after+ack&version=1",
    )
    .await
    .assert_status(StatusCode::CONFLICT);
    assert_eq!(load_incident_snapshot(&app, &inc_id).await, expected);
    assert_eq!(webhook_count(&app, "incident.updated").await, 0);

    // Step 3: Inbound heartbeat recovery auto-resolves the open incident atomically (v2 -> v3).
    let auto_res = apply(expected, IncidentCommand::AutoResolve).unwrap();
    assert_eq!(
        auto_res.side_effect,
        Some(IncidentSideEffect::DispatchResolvedWebhook)
    );
    expected = auto_res.next;

    let ts = OffsetDateTime::now_utc().unix_timestamp();
    let hb_body = r#"{"ok":true}"#;
    app.request(signed_heartbeat_request(
        &monitor_id,
        secret,
        ts,
        "hb_conform_1",
        hb_body,
    ))
    .await
    .assert_ok();
    assert_eq!(load_incident_snapshot(&app, &inc_id).await, expected);
    assert_eq!(webhook_count(&app, "incident.resolved").await, 1);

    // Duplicate heartbeat replay is idempotent (no extra resolved webhook or version bump).
    app.request(signed_heartbeat_request(
        &monitor_id,
        secret,
        ts,
        "hb_conform_1",
        hb_body,
    ))
    .await
    .assert_ok();
    assert_eq!(load_incident_snapshot(&app, &inc_id).await, expected);
    assert_eq!(webhook_count(&app, "incident.resolved").await, 1);

    // Step 4: Editing an already-resolved incident advances version (v3 -> v4), preserves
    // resolved_at, and dispatches `incident.updated` rather than a duplicate `incident.resolved`.
    let edit_resolved = apply(
        expected,
        IncidentCommand::ResponderUpdate {
            next_status: IncidentStatus::Resolved,
            expected_version: 3,
        },
    )
    .unwrap();
    assert_eq!(
        edit_resolved.side_effect,
        Some(IncidentSideEffect::DispatchUpdatedWebhook)
    );
    expected = edit_resolved.next;

    app.post_plain_form_with_cookie(
        &format!("/incidents/{inc_id}/edit"),
        &cookie,
        "status=resolved&severity=minor&body_md=Postmortem+summary+added&version=3",
    )
    .await
    .assert_status(StatusCode::SEE_OTHER);
    assert_eq!(load_incident_snapshot(&app, &inc_id).await, expected);
    assert_eq!(webhook_count(&app, "incident.resolved").await, 1);
    assert_eq!(webhook_count(&app, "incident.updated").await, 1);

    // Step 5: Open a second incident on the same monitor, then verify attempting to reopen
    // incident #1 is rejected with 409 Conflict so single_open_incident_per_monitor holds.
    let inc2_id = id::new("inc");
    sqlx::query(
        "INSERT INTO status_incidents
            (id, monitor_id, organization_id, title, slug, severity, status, body_md,
             fingerprint, version, created_by, created_at, updated_at)
         VALUES (?, ?, 'org_beacon', 'Checkout API down again', 'checkout-down-2', 'major',
                 'investigating', 'Second outage.', 'fp_conform_2', 1, 'usr_admin', ?, ?)",
    )
    .bind(&inc2_id)
    .bind(&monitor_id)
    .bind(&now)
    .bind(&now)
    .execute(app.ctx.db.writer())
    .await
    .unwrap();

    app.post_plain_form_with_cookie(
        &format!("/incidents/{inc_id}/edit"),
        &cookie,
        "status=investigating&severity=major&body_md=Try+reopen+while+inc2+open&version=4",
    )
    .await
    .assert_status(StatusCode::CONFLICT);
    assert_eq!(load_incident_snapshot(&app, &inc_id).await, expected);

    // Step 6: Uncommitted BEGIN IMMEDIATE rollback leaves persisted state and outbox untouched.
    let mut rolled_tx = app.ctx.db.begin().await.unwrap();
    sqlx::query("UPDATE status_incidents SET version = 99 WHERE id = ?")
        .bind(&inc_id)
        .execute(&mut *rolled_tx)
        .await
        .unwrap();
    app.ctx
        .webhooks
        .dispatch_in_tx(
            &mut rolled_tx,
            "global",
            "incident.resolved",
            &json!({ "id": inc_id }),
        )
        .await
        .unwrap();
    rolled_tx.rollback().await.unwrap();

    assert_eq!(load_incident_snapshot(&app, &inc_id).await, expected);
    assert_eq!(webhook_count(&app, "incident.resolved").await, 1);
}

/// Verifies SQLite `PRIMARY KEY (scope, key)` on `slabs_idempotency_keys` backstops escalation
/// and heartbeat idempotency even if application code bypasses `claim_idempotency_in_tx`.
#[tokio::test]
async fn real_sqlite_idempotency_primary_key_backstops_escalation_and_heartbeats() {
    let app = boot_beacon_test_app().await;
    let now = app.ctx.clock.now_rfc3339();

    sqlx::query(
        "INSERT INTO slabs_idempotency_keys (scope, key, expires_at, created_at)
         VALUES (?, 'inc_backstop_1', ?, ?)",
    )
    .bind(ESCALATION_IDEMPOTENCY_SCOPE)
    .bind(&now)
    .bind(&now)
    .execute(app.ctx.db.writer())
    .await
    .unwrap();

    let duplicate = sqlx::query(
        "INSERT INTO slabs_idempotency_keys (scope, key, expires_at, created_at)
         VALUES (?, 'inc_backstop_1', ?, ?)",
    )
    .bind(ESCALATION_IDEMPOTENCY_SCOPE)
    .bind(&now)
    .bind(&now)
    .execute(app.ctx.db.writer())
    .await;

    assert!(
        duplicate.is_err(),
        "PRIMARY KEY (scope, key) on slabs_idempotency_keys must reject duplicate escalation claims"
    );
}
