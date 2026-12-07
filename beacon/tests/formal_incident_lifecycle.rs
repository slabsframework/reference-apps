//! Stateright formal model of Beacon Probes's monitor-probe, incident lifecycle,
//! optimistic-locking responder edits, signed-link acknowledgements, and
//! delayed SLA escalation protocol.
//!
//! Mirrors the exact transaction boundaries in:
//! - `jobs/check_monitors.rs` (pre-tx HTTP probe -> `BEGIN IMMEDIATE` state transition)
//! - `slabs/incidents/update_incident.rs` (`WHERE id = ? AND version = ?` optimistic lock)
//! - `slabs/incidents/acknowledge_incident.rs` (`COALESCE(acknowledged_at, ?)` sticky ack)
//! - `jobs/escalate_incident.rs` (`BEGIN IMMEDIATE` re-check before dispatching escalation)

use stateright::{Checker, Model, Property};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum MonitorStatus {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum IncidentStatus {
    Investigating,
    Identified,
    Monitoring,
    Resolved,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum AckSource {
    SignedLinkA,
    SignedLinkB,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum ResponderEdit {
    Identify,
    Monitor,
    Resolve,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Incident {
    id: u8,
    status: IncidentStatus,
    version: u8,
    resolved_at_set: bool,
    acknowledged_by: Option<AckSource>,
    escalated: bool,
    escalation_scheduled: bool,
    /// Records whether an escalation committed while the incident was already
    /// acknowledged or resolved (must always remain false).
    false_escalation: bool,
}

/// Models an in-flight `escalate_incident` job that has already checked state
/// outside the transaction (only reachable when `atomic_escalation_check == false`).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct StaleEscalationRead {
    incident_id: u8,
}

/// Models a responder who loaded an incident at `loaded_version` and is about
/// to submit `POST /incidents/{id}/edit` with optimistic locking.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PendingResponder {
    incident_id: u8,
    loaded_version: u8,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct BeaconState {
    monitor_status: MonitorStatus,
    consecutive_failures: u8,
    next_incident_id: u8,
    /// Open or resolved incidents created for this monitor (capped for bounded BFS).
    incidents: Vec<Incident>,
    /// Two concurrent responders holding possibly stale versions.
    responder_a: Option<PendingResponder>,
    responder_b: Option<PendingResponder>,
    /// Tracks whether a concurrent stale responder edit was cleanly rejected with 409.
    stale_responder_conflict_seen: bool,
    /// Tracks whether a responder edit silently overwrote a newer version.
    lost_update_detected: bool,
    /// Tracks whether an ack ever overwrote or cleared an earlier ack.
    ack_overwritten: bool,
    /// Tracks whether any version ever stayed the same or decreased on mutation.
    version_regressed: bool,
    /// Models the pre-tx read phase for the buggy (non-atomic) escalation variant.
    stale_escalation_read: Option<StaleEscalationRead>,
    /// Total actions taken (bounds BFS depth while covering all interleavings).
    steps: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum BeaconAction {
    /// A monitor probe completes with failure and commits inside `BEGIN IMMEDIATE`.
    ProbeFail,
    /// A monitor probe completes with HTTP 200 and commits inside `BEGIN IMMEDIATE`.
    ProbeSucceed,
    /// Responder A loads the latest incident version.
    ResponderALoad,
    /// Responder B loads the latest incident version.
    ResponderBLoad,
    /// Responder A submits an edit with its loaded version.
    ResponderASubmit(ResponderEdit),
    /// Responder B submits an edit with its loaded version.
    ResponderBSubmit(ResponderEdit),
    /// Signed-link acknowledgement arrives for the latest incident.
    Acknowledge(AckSource),
    /// Delayed `escalate_incident` job runs atomically inside `BEGIN IMMEDIATE`.
    EscalateAtomic,
    /// Buggy non-atomic escalation phase 1: read on `ctx.db.reader()` before `tx`.
    EscalateStaleRead,
    /// Buggy non-atomic escalation phase 2: commit dispatch inside `tx` without re-checking.
    EscalateStaleCommit,
}

struct BeaconIncidentModel {
    max_steps: u8,
    max_incidents: u8,
    atomic_escalation_check: bool,
}

impl BeaconIncidentModel {
    fn production() -> Self {
        Self {
            max_steps: 6,
            max_incidents: 2,
            atomic_escalation_check: true,
        }
    }

    fn buggy_non_atomic_escalation() -> Self {
        Self {
            max_steps: 5,
            max_incidents: 1,
            atomic_escalation_check: false,
        }
    }
}

impl Model for BeaconIncidentModel {
    type State = BeaconState;
    type Action = BeaconAction;

    fn init_states(&self) -> Vec<Self::State> {
        vec![BeaconState {
            monitor_status: MonitorStatus::Up,
            consecutive_failures: 0,
            next_incident_id: 1,
            incidents: Vec::new(),
            responder_a: None,
            responder_b: None,
            stale_responder_conflict_seen: false,
            lost_update_detected: false,
            ack_overwritten: false,
            version_regressed: false,
            stale_escalation_read: None,
            steps: 0,
        }]
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        if state.steps >= self.max_steps {
            return;
        }

        actions.push(BeaconAction::ProbeFail);
        actions.push(BeaconAction::ProbeSucceed);

        if let Some(latest) = state.incidents.last() {
            if state.responder_a.is_none() {
                actions.push(BeaconAction::ResponderALoad);
            } else {
                actions.push(BeaconAction::ResponderASubmit(ResponderEdit::Identify));
                actions.push(BeaconAction::ResponderASubmit(ResponderEdit::Monitor));
                actions.push(BeaconAction::ResponderASubmit(ResponderEdit::Resolve));
            }

            if state.responder_b.is_none() {
                actions.push(BeaconAction::ResponderBLoad);
            } else {
                actions.push(BeaconAction::ResponderBSubmit(ResponderEdit::Identify));
                actions.push(BeaconAction::ResponderBSubmit(ResponderEdit::Resolve));
            }

            actions.push(BeaconAction::Acknowledge(AckSource::SignedLinkA));
            actions.push(BeaconAction::Acknowledge(AckSource::SignedLinkB));

            if latest.escalation_scheduled {
                if self.atomic_escalation_check {
                    actions.push(BeaconAction::EscalateAtomic);
                } else if state.stale_escalation_read.is_none() {
                    actions.push(BeaconAction::EscalateStaleRead);
                }
            }
        }

        if !self.atomic_escalation_check && state.stale_escalation_read.is_some() {
            actions.push(BeaconAction::EscalateStaleCommit);
        }
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = state.clone();
        next.steps = next.steps.saturating_add(1);

        match action {
            BeaconAction::ProbeFail => {
                // Mirrors check_monitors.rs: re-reads current consecutive_failures inside BEGIN IMMEDIATE.
                let next_failures = next.consecutive_failures.saturating_add(1).min(3);
                next.monitor_status = MonitorStatus::Down;
                next.consecutive_failures = next_failures;

                let has_open = next
                    .incidents
                    .iter()
                    .any(|inc| inc.status != IncidentStatus::Resolved);

                if next_failures >= 2
                    && !has_open
                    && next.incidents.len() < usize::from(self.max_incidents)
                {
                    let id = next.next_incident_id;
                    next.next_incident_id = next.next_incident_id.saturating_add(1);
                    next.incidents.push(Incident {
                        id,
                        status: IncidentStatus::Investigating,
                        version: 1,
                        resolved_at_set: false,
                        acknowledged_by: None,
                        escalated: false,
                        escalation_scheduled: true,
                        false_escalation: false,
                    });
                }
            }
            BeaconAction::ProbeSucceed => {
                let was_down = next.monitor_status == MonitorStatus::Down;
                next.monitor_status = MonitorStatus::Up;
                next.consecutive_failures = 0;

                if was_down {
                    for inc in &mut next.incidents {
                        if inc.status != IncidentStatus::Resolved {
                            let old_ver = inc.version;
                            inc.status = IncidentStatus::Resolved;
                            inc.resolved_at_set = true;
                            inc.version = inc.version.saturating_add(1);
                            if inc.version <= old_ver {
                                next.version_regressed = true;
                            }
                        }
                    }
                }
            }
            BeaconAction::ResponderALoad => {
                if let Some(latest) = next.incidents.last() {
                    next.responder_a = Some(PendingResponder {
                        incident_id: latest.id,
                        loaded_version: latest.version,
                    });
                }
            }
            BeaconAction::ResponderBLoad => {
                if let Some(latest) = next.incidents.last() {
                    next.responder_b = Some(PendingResponder {
                        incident_id: latest.id,
                        loaded_version: latest.version,
                    });
                }
            }
            BeaconAction::ResponderASubmit(edit) => {
                if let Some(pending) = next.responder_a.take() {
                    apply_responder_edit(&mut next, pending, edit);
                }
            }
            BeaconAction::ResponderBSubmit(edit) => {
                if let Some(pending) = next.responder_b.take() {
                    apply_responder_edit(&mut next, pending, edit);
                }
            }
            BeaconAction::Acknowledge(source) => {
                if let Some(inc) = next.incidents.last_mut() {
                    // Mirrors acknowledge_incident.rs: COALESCE(acknowledged_by, source)
                    let prev_ack = inc.acknowledged_by;
                    if inc.acknowledged_by.is_none() {
                        inc.acknowledged_by = Some(source);
                    }
                    if prev_ack.is_some() && inc.acknowledged_by != prev_ack {
                        next.ack_overwritten = true;
                    }
                }
            }
            BeaconAction::EscalateAtomic => {
                if let Some(inc) = next.incidents.last_mut() {
                    if inc.escalation_scheduled {
                        inc.escalation_scheduled = false;
                        // Atomic check inside BEGIN IMMEDIATE tx:
                        if inc.status != IncidentStatus::Resolved && inc.acknowledged_by.is_none() {
                            inc.escalated = true;
                        }
                    }
                }
            }
            BeaconAction::EscalateStaleRead => {
                if let Some(inc) = next.incidents.last_mut() {
                    if inc.escalation_scheduled {
                        inc.escalation_scheduled = false;
                        // Buggy pre-tx read: caches decision before acquiring write lock.
                        if inc.status != IncidentStatus::Resolved && inc.acknowledged_by.is_none() {
                            next.stale_escalation_read = Some(StaleEscalationRead {
                                incident_id: inc.id,
                            });
                        }
                    }
                }
            }
            BeaconAction::EscalateStaleCommit => {
                if let Some(read) = next.stale_escalation_read.take() {
                    if let Some(inc) = next
                        .incidents
                        .iter_mut()
                        .find(|inc| inc.id == read.incident_id)
                    {
                        if inc.status == IncidentStatus::Resolved || inc.acknowledged_by.is_some() {
                            inc.false_escalation = true;
                        }
                        inc.escalated = true;
                    }
                }
            }
        }

        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("single_open_incident_per_monitor", |_, state| {
                state
                    .incidents
                    .iter()
                    .filter(|inc| inc.status != IncidentStatus::Resolved)
                    .count()
                    <= 1
            }),
            Property::<Self>::always("no_lost_responder_update", |_, state| {
                !state.lost_update_detected
            }),
            Property::<Self>::always("version_monotonically_increases", |_, state| {
                !state.version_regressed && state.incidents.iter().all(|inc| inc.version >= 1)
            }),
            Property::<Self>::always("resolved_at_matches_status", |_, state| {
                state
                    .incidents
                    .iter()
                    .all(|inc| inc.resolved_at_set == (inc.status == IncidentStatus::Resolved))
            }),
            Property::<Self>::always("ack_is_sticky_and_idempotent", |_, state| {
                !state.ack_overwritten
            }),
            Property::<Self>::always("no_false_escalation_after_ack_or_resolve", |_, state| {
                state.incidents.iter().all(|inc| !inc.false_escalation)
            }),
            Property::<Self>::sometimes("reaches_auto_opened_incident", |_, state| {
                !state.incidents.is_empty()
            }),
            Property::<Self>::sometimes("reaches_escalation_when_unacked", |_, state| {
                state
                    .incidents
                    .iter()
                    .any(|inc| inc.escalated && !inc.false_escalation)
            }),
            Property::<Self>::sometimes("reaches_auto_resolve_after_recovery", |_, state| {
                state.monitor_status == MonitorStatus::Up
                    && state
                        .incidents
                        .iter()
                        .any(|inc| inc.status == IncidentStatus::Resolved && inc.version >= 2)
            }),
            Property::<Self>::sometimes("reaches_stale_responder_conflict", |_, state| {
                state.stale_responder_conflict_seen
            }),
        ]
    }
}

fn apply_responder_edit(state: &mut BeaconState, pending: PendingResponder, edit: ResponderEdit) {
    let Some(inc) = state
        .incidents
        .iter_mut()
        .find(|inc| inc.id == pending.incident_id)
    else {
        return;
    };

    // Mirrors `WHERE id = ? AND version = ?` in slabs/incidents/update_incident.rs.
    if inc.version != pending.loaded_version {
        // 409 Conflict — stale edit rejected without mutating state.
        state.stale_responder_conflict_seen = true;
        return;
    }

    let old_version = inc.version;
    inc.status = match edit {
        ResponderEdit::Identify => IncidentStatus::Identified,
        ResponderEdit::Monitor => IncidentStatus::Monitoring,
        ResponderEdit::Resolve => IncidentStatus::Resolved,
    };
    inc.resolved_at_set = inc.status == IncidentStatus::Resolved;
    inc.version = inc.version.saturating_add(1);

    if inc.version <= old_version {
        state.version_regressed = true;
    }
    if old_version != pending.loaded_version {
        state.lost_update_detected = true;
    }
}

#[test]
fn beacon_incident_lifecycle_invariants_hold_exhaustively() {
    let checker = BeaconIncidentModel::production()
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
fn non_atomic_escalation_check_produces_toctou_counterexample() {
    let checker = BeaconIncidentModel::buggy_non_atomic_escalation()
        .checker()
        .spawn_bfs()
        .join();
    let counterexample = checker.discovery("no_false_escalation_after_ack_or_resolve");
    assert!(
        counterexample.is_some(),
        "expected Stateright to find a TOCTOU false-escalation counterexample when escalate_incident reads outside BEGIN IMMEDIATE"
    );
}
