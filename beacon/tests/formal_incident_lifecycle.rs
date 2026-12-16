//! Stateright formal model and live SQLite conformance suite for Beacon Probes's
//! monitor-to-incident lifecycle.
//!
//! Both the Stateright model and Beacon's production handlers execute the same pure
//! transition core in `slabs/_incident_state.rs` (`apply` and `apply_monitor_probe`),
//! verifying invariants across:
//! - `jobs/check_monitors.rs` (scheduled probes, maintenance suppression, auto-open, auto-resolve)
//! - `slabs/monitors/ping.rs` (heartbeat check-in recovery and auto-resolve)
//! - `slabs/monitors/run_check_now.rs` (manual probe and auto-resolve)
//! - `slabs/incidents/post_update.rs` and `signed_update_post.rs` (append-only updates and single resolved webhook)

use beacon::discovered_slabs::_incident_state::{
    apply, apply_monitor_probe, IncidentCommand, IncidentSideEffect, IncidentSnapshot,
    IncidentStatus, MonitorIncidentEffect, MonitorSnapshot, MonitorStatus, ProbeOutcome,
};
use beacon::discovered_slabs::_webhooks::WEBHOOK_SCOPE;
use slabs::prelude::id;
use slabs::test::TestApp;
use stateright::{Checker, Model, Property};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct IncidentSlot {
    snapshot: IncidentSnapshot,
    resolved_webhooks: u8,
    duplicate_resolved_webhook: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct BeaconState {
    monitor_status: MonitorStatus,
    consecutive_failures: u8,
    monitor_enabled: bool,
    in_maintenance: bool,
    recovering: bool,
    incidents: [Option<IncidentSlot>; 2],
    saw_heartbeat_recovery: bool,
    saw_recovery_debounce: bool,
    saw_maintenance_suppressed_outage: bool,
    saw_update_while_resolved: bool,
    saw_paused_probe_ignored: bool,
    steps: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum BeaconAction {
    ScheduledDown,
    ScheduledUp,
    HeartbeatUp,
    TogglePause,
    ToggleMaintenance,
    PostUpdate { target: IncidentStatus },
    Acknowledge,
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
                in_maintenance: false,
                recovering: false,
                incidents: [
                    Some(IncidentSlot {
                        snapshot: IncidentSnapshot {
                            status: IncidentStatus::Down,
                            acknowledged: false,
                            resolved_at_set: false,
                        },
                        resolved_webhooks: 0,
                        duplicate_resolved_webhook: false,
                    }),
                    None,
                ],
                saw_heartbeat_recovery: false,
                saw_recovery_debounce: false,
                saw_maintenance_suppressed_outage: false,
                saw_update_while_resolved: false,
                saw_paused_probe_ignored: false,
                steps: 0,
            }]
        } else {
            vec![BeaconState {
                monitor_status: MonitorStatus::Up,
                consecutive_failures: 0,
                monitor_enabled: true,
                in_maintenance: false,
                recovering: false,
                incidents: [None, None],
                saw_heartbeat_recovery: false,
                saw_recovery_debounce: false,
                saw_maintenance_suppressed_outage: false,
                saw_update_while_resolved: false,
                saw_paused_probe_ignored: false,
                steps: 0,
            }]
        }
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        if self.fair_liveness {
            let settled = state.incidents[0].is_some_and(|inc| !inc.snapshot.status.is_open());
            if settled {
                return;
            }
            actions.push(BeaconAction::ScheduledUp);
            actions.push(BeaconAction::HeartbeatUp);
            actions.push(BeaconAction::PostUpdate {
                target: IncidentStatus::Resolved,
            });
            return;
        }

        if state.steps >= self.max_steps {
            return;
        }

        actions.push(BeaconAction::ScheduledDown);
        actions.push(BeaconAction::ScheduledUp);
        actions.push(BeaconAction::HeartbeatUp);
        actions.push(BeaconAction::TogglePause);
        actions.push(BeaconAction::ToggleMaintenance);

        if Self::latest_slot(state).is_some() {
            actions.push(BeaconAction::PostUpdate {
                target: IncidentStatus::Degraded,
            });
            actions.push(BeaconAction::PostUpdate {
                target: IncidentStatus::Resolved,
            });
            actions.push(BeaconAction::Acknowledge);
        }
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = *state;
        if !self.fair_liveness {
            next.steps = next.steps.saturating_add(1);
        }

        match action {
            BeaconAction::ScheduledDown => {
                let had_open = Self::has_open_incident(&next);
                let probe = apply_monitor_probe(
                    MonitorSnapshot {
                        status: next.monitor_status,
                        consecutive_failures: i64::from(next.consecutive_failures),
                        enabled: next.monitor_enabled,
                        has_open_incident: had_open,
                        in_maintenance: next.in_maintenance,
                        recovery_ready: next.recovering,
                    },
                    ProbeOutcome::ScheduledDown,
                );
                if !probe.record_check {
                    next.saw_paused_probe_ignored = true;
                    return Some(next);
                }
                if next.in_maintenance
                    && probe.next_consecutive_failures >= 2
                    && !had_open
                    && probe.incident_effect == MonitorIncidentEffect::None
                {
                    next.saw_maintenance_suppressed_outage = true;
                }
                next.monitor_status = probe.next_status;
                next.consecutive_failures =
                    u8::try_from(probe.next_consecutive_failures.min(2)).unwrap_or(2);
                next.monitor_enabled = probe.next_enabled;

                match probe.incident_effect {
                    MonitorIncidentEffect::OpenAutoIncident => {
                        next.recovering = false;
                        let target_slot = if next.incidents[0].is_none() {
                            Some(0usize)
                        } else if next.incidents[1].is_none() {
                            Some(1usize)
                        } else {
                            None
                        };
                        if let Some(idx) = target_slot {
                            next.incidents[idx] = Some(IncidentSlot {
                                snapshot: IncidentSnapshot {
                                    status: IncidentStatus::Down,
                                    acknowledged: false,
                                    resolved_at_set: false,
                                },
                                resolved_webhooks: 0,
                                duplicate_resolved_webhook: false,
                            });
                        }
                    }
                    MonitorIncidentEffect::ClearRecovery => {
                        next.recovering = false;
                    }
                    _ => {}
                }
            }
            BeaconAction::ScheduledUp => {
                let probe = apply_monitor_probe(
                    MonitorSnapshot {
                        status: next.monitor_status,
                        consecutive_failures: i64::from(next.consecutive_failures),
                        enabled: next.monitor_enabled,
                        has_open_incident: Self::has_open_incident(&next),
                        in_maintenance: next.in_maintenance,
                        recovery_ready: next.recovering,
                    },
                    ProbeOutcome::ScheduledUp,
                );
                if !probe.record_check {
                    next.saw_paused_probe_ignored = true;
                    return Some(next);
                }
                next.monitor_status = probe.next_status;
                next.consecutive_failures = 0;
                match probe.incident_effect {
                    MonitorIncidentEffect::MarkRecovering => {
                        next.recovering = true;
                        next.saw_recovery_debounce = true;
                    }
                    MonitorIncidentEffect::ClearRecovery => {
                        next.recovering = false;
                    }
                    MonitorIncidentEffect::AutoResolveOpenIncidents => {
                        next.recovering = false;
                        auto_resolve_open_slots(&mut next);
                    }
                    _ => {}
                }
            }
            BeaconAction::HeartbeatUp => {
                let probe = apply_monitor_probe(
                    MonitorSnapshot {
                        status: next.monitor_status,
                        consecutive_failures: i64::from(next.consecutive_failures),
                        enabled: next.monitor_enabled,
                        has_open_incident: Self::has_open_incident(&next),
                        in_maintenance: next.in_maintenance,
                        recovery_ready: next.recovering,
                    },
                    ProbeOutcome::HeartbeatUp,
                );
                next.monitor_status = probe.next_status;
                next.consecutive_failures = 0;
                if probe.incident_effect == MonitorIncidentEffect::AutoResolveOpenIncidents {
                    next.recovering = false;
                    auto_resolve_open_slots(&mut next);
                    next.saw_heartbeat_recovery = true;
                }
            }
            BeaconAction::TogglePause => {
                next.monitor_enabled = !next.monitor_enabled;
            }
            BeaconAction::ToggleMaintenance => {
                next.in_maintenance = !next.in_maintenance;
            }
            BeaconAction::PostUpdate { target } => {
                let (slot_idx, slot) = Self::latest_slot(&next)?;
                let was_resolved = !slot.snapshot.status.is_open();
                let transition = apply(
                    slot.snapshot,
                    IncidentCommand::PostUpdate {
                        next_status: target,
                    },
                );
                if was_resolved && target == IncidentStatus::Resolved {
                    next.saw_update_while_resolved = true;
                }
                let dispatches_resolved =
                    transition.side_effect == Some(IncidentSideEffect::DispatchResolvedWebhook);
                if let Some(ref mut current_slot) = next.incidents[slot_idx] {
                    current_slot.snapshot = transition.next;
                    if dispatches_resolved {
                        current_slot.resolved_webhooks =
                            current_slot.resolved_webhooks.saturating_add(1);
                    }
                    if was_resolved && dispatches_resolved {
                        current_slot.duplicate_resolved_webhook = true;
                    }
                }
            }
            BeaconAction::Acknowledge => {
                let (slot_idx, slot) = Self::latest_slot(&next)?;
                let transition = apply(slot.snapshot, IncidentCommand::Acknowledge);
                if transition.persist_incident {
                    if let Some(ref mut current_slot) = next.incidents[slot_idx] {
                        current_slot.snapshot = transition.next;
                    }
                }
            }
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
            Property::<Self>::always("resolved_at_matches_status", |_, state| {
                state.incidents.iter().flatten().all(|inc| {
                    inc.snapshot.resolved_at_set
                        == (inc.snapshot.status == IncidentStatus::Resolved)
                })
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
                "open_incident_resolves",
                |_, state| state.incidents[0].is_some_and(|inc| !inc.snapshot.status.is_open()),
            ));
        } else {
            props.extend([
                Property::<Self>::sometimes("reaches_auto_opened_incident", |_, state| {
                    state.incidents[0].is_some()
                }),
                Property::<Self>::sometimes("reaches_recovery_debounce", |_, state| {
                    state.saw_recovery_debounce
                }),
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
                    "reaches_maintenance_suppresses_auto_incident",
                    |_, state| state.saw_maintenance_suppressed_outage,
                ),
                Property::<Self>::sometimes("reaches_update_already_resolved", |_, state| {
                    state.saw_update_while_resolved
                }),
                Property::<Self>::sometimes("reaches_paused_monitor_ignores_probe", |_, state| {
                    state.saw_paused_probe_ignored
                }),
            ]);
        }

        props
    }
}

fn auto_resolve_open_slots(state: &mut BeaconState) {
    for slot in state.incidents.iter_mut().flatten() {
        let transition = apply(slot.snapshot, IncidentCommand::AutoResolve);
        if transition.persist_incident {
            slot.snapshot = transition.next;
            if transition.side_effect == Some(IncidentSideEffect::DispatchResolvedWebhook) {
                slot.resolved_webhooks = slot.resolved_webhooks.saturating_add(1);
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
        unique_states >= 500,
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
        checker.unique_state_count() >= 4,
        "expected non-trivial liveness state space, got {}",
        checker.unique_state_count()
    );
}

async fn boot_beacon_test_app() -> TestApp {
    let app = TestApp::boot(
        "beacon",
        &beacon::MIGRATOR,
        beacon::collect_slabs(),
        beacon::collect_jobs(),
    )
    .await;
    let now = app.ctx.clock.now_rfc3339();
    for user_id in ["usr_1", "usr_admin"] {
        sqlx::query("INSERT INTO users (id, email, name, created_at) VALUES (?, ?, ?, ?)")
            .bind(user_id)
            .bind(format!("{user_id}@example.test"))
            .bind(user_id)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
    }
    app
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

#[tokio::test]
async fn live_sqlite_append_only_updates_and_single_resolved_webhook() {
    let app = boot_beacon_test_app().await;
    let cookie = app.acting_as("usr_admin", "member").await;

    app.ctx
        .webhooks
        .register(
            WEBHOOK_SCOPE,
            "Ops Hook",
            "https://hooks.example.test/beacon",
            &[
                "incident.created".to_string(),
                "incident.updated".to_string(),
                "incident.resolved".to_string(),
            ],
        )
        .await
        .unwrap();

    let now = app.ctx.clock.now_rfc3339();
    let inc_id = id::new("inc");
    sqlx::query(
        "INSERT INTO status_incidents
         (id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at)
         VALUES (?, 'Database latency', 'database-latency', 'major', 'down', 'Queries timing out.', 'fp_live_1', 1, 'usr_admin', ?, ?)",
    )
    .bind(&inc_id)
    .bind(&now)
    .bind(&now)
    .execute(app.ctx.db.writer())
    .await
    .unwrap();

    // Resolve via append-only update -> dispatches 1 incident.resolved webhook.
    app.post_plain_form_with_cookie(
        &format!("/incidents/{inc_id}/updates"),
        &cookie,
        "status=resolved&body_md=Connection+pool+recovered.",
    )
    .await
    .assert_redirect(&format!("/incidents/{inc_id}"));
    assert_eq!(webhook_count(&app, "incident.resolved").await, 1);

    // Post a follow-up postmortem note while already resolved -> dispatches incident.updated, NOT a second incident.resolved.
    app.post_plain_form_with_cookie(
        &format!("/incidents/{inc_id}/updates"),
        &cookie,
        "status=resolved&body_md=Root+cause+was+a+stale+index.",
    )
    .await
    .assert_redirect(&format!("/incidents/{inc_id}"));
    assert_eq!(webhook_count(&app, "incident.resolved").await, 1);
    assert_eq!(webhook_count(&app, "incident.updated").await, 1);

    let (update_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM incident_updates WHERE incident_id = ?")
            .bind(&inc_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
    assert_eq!(update_count, 2);
}

#[tokio::test]
async fn live_sqlite_heartbeat_ping_auto_resolves_open_incident_and_records_downtime() {
    let app = boot_beacon_test_app().await;
    let now = app.ctx.clock.now_rfc3339();
    let mon_id = id::new("mon");
    let inc_id = id::new("inc");
    let token = "tok_conformance_heartbeat_123456";
    let token_hash = app.ctx.auth.hash_token(token);
    let token_enc = app.ctx.auth.encrypt_str("monitor_ping", token).unwrap();

    sqlx::query(
        "INSERT INTO monitors
         (id, name, slug, url, method, expected_status, interval_secs,
          ping_token_hash, ping_token_enc, position, status, consecutive_failures,
          enabled, created_by, created_at, updated_at)
         VALUES (?, 'Nightly Backup', 'nightly-backup', 'https://backup.example.test', 'GET', 0, 60,
                 ?, ?, 1.0, 'down', 3, 1, 'usr_admin', ?, ?)",
    )
    .bind(&mon_id)
    .bind(&token_hash)
    .bind(&token_enc)
    .bind(&now)
    .bind(&now)
    .execute(app.ctx.db.writer())
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO status_incidents
         (id, monitor_id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at)
         VALUES (?, ?, 'Nightly Backup is down', 'nightly-down', 'major', 'down', 'Missed check-in.', 'fp_hb_1', 1, 'usr_admin', ?, ?)",
    )
    .bind(&inc_id)
    .bind(&mon_id)
    .bind(&now)
    .bind(&now)
    .execute(app.ctx.db.writer())
    .await
    .unwrap();

    app.advance_time(Duration::from_secs(180));

    let req = axum::http::Request::builder()
        .method(axum::http::Method::POST)
        .uri(format!("/ping/{token}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let res = app.request(req).await;
    res.assert_ok();

    let (status, resolved_at): (String, Option<String>) =
        sqlx::query_as("SELECT status, resolved_at FROM status_incidents WHERE id = ?")
            .bind(&inc_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
    assert_eq!(status, "resolved");
    assert!(resolved_at.is_some());

    let (latest_note,): (String,) = sqlx::query_as(
        "SELECT body_md FROM incident_updates WHERE incident_id = ? ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&inc_id)
    .fetch_one(app.ctx.db.reader())
    .await
    .unwrap();
    assert!(latest_note.contains("3 minutes"));
}
