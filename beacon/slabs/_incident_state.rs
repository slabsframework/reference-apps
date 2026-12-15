//! Pure state-transition core for Beacon's monitor-to-incident lifecycle.
//!
//! All HTTP slabs (`slabs/incidents/*`, `slabs/webhooks/receive_heartbeat.rs`,
//! `slabs/monitors/run_check_now.rs`), background jobs (`jobs/check_monitors.rs`,
//! `jobs/escalate_incident.rs`), and the Stateright formal model in
//! `tests/formal_incident_lifecycle.rs` execute these exact pure functions so
//! production code and formal verification cannot drift.

/// Scope in `slabs_idempotency_keys` that enforces at-most-once SLA escalation per incident.
pub const ESCALATION_IDEMPOTENCY_SCOPE: &str = "incident_escalation";

/// Consecutive failed scheduled checks required before opening an automated incident.
pub const AUTO_OPEN_FAILURE_THRESHOLD: i64 = 2;

/// Consecutive failed scheduled checks after which a monitor is automatically paused.
pub const AUTO_PAUSE_FAILURE_THRESHOLD: i64 = 60;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IncidentStatus {
    Investigating,
    Identified,
    Monitoring,
    Resolved,
}

impl IncidentStatus {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "investigating" => Some(Self::Investigating),
            "identified" => Some(Self::Identified),
            "monitoring" => Some(Self::Monitoring),
            "resolved" => Some(Self::Resolved),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Investigating => "investigating",
            Self::Identified => "identified",
            Self::Monitoring => "monitoring",
            Self::Resolved => "resolved",
        }
    }

    pub const fn is_open(self) -> bool {
        !matches!(self, Self::Resolved)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct IncidentSnapshot {
    pub status: IncidentStatus,
    pub version: i64,
    pub acknowledged: bool,
    pub resolved_at_set: bool,
    pub escalated: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IncidentCommand {
    /// Responder submits an edit carrying the optimistic-lock `expected_version`.
    ResponderUpdate {
        next_status: IncidentStatus,
        expected_version: i64,
    },
    /// Signed-link acknowledgement (`POST /incidents/{id}/ack`).
    Acknowledge,
    /// Monitor recovered (`down`/`degraded` -> `up`) via probe, manual check, or heartbeat.
    AutoResolve,
    /// Delayed `escalate_incident` SLA job executes.
    Escalate,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ResolvedAtOp {
    /// Preserve the existing `resolved_at` timestamp (or `NULL`).
    Keep,
    /// Set `resolved_at = now` on transition into `resolved`.
    SetNow,
    /// Clear `resolved_at = NULL` when reopening a resolved incident.
    Clear,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IncidentSideEffect {
    DispatchUpdatedWebhook,
    DispatchResolvedWebhook,
    DispatchEscalation,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct IncidentTransition {
    pub next: IncidentSnapshot,
    /// Whether `status_incidents` itself must be updated in SQLite.
    pub persist_incident: bool,
    pub resolved_at_op: ResolvedAtOp,
    pub side_effect: Option<IncidentSideEffect>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IncidentTransitionError {
    /// Optimistic offline lock mismatch (`expected_version != current.version`).
    VersionConflict { expected: i64, actual: i64 },
}

/// Pure incident transition function shared by production handlers and Stateright.
pub fn apply(
    current: IncidentSnapshot,
    cmd: IncidentCommand,
) -> Result<IncidentTransition, IncidentTransitionError> {
    match cmd {
        IncidentCommand::ResponderUpdate {
            next_status,
            expected_version,
        } => {
            if current.version != expected_version {
                return Err(IncidentTransitionError::VersionConflict {
                    expected: expected_version,
                    actual: current.version,
                });
            }

            let transitioning_to_resolved =
                current.status.is_open() && next_status == IncidentStatus::Resolved;
            let resolved_at_op = if next_status == IncidentStatus::Resolved {
                if current.resolved_at_set {
                    ResolvedAtOp::Keep
                } else {
                    ResolvedAtOp::SetNow
                }
            } else {
                ResolvedAtOp::Clear
            };
            let side_effect = if transitioning_to_resolved {
                Some(IncidentSideEffect::DispatchResolvedWebhook)
            } else {
                Some(IncidentSideEffect::DispatchUpdatedWebhook)
            };

            Ok(IncidentTransition {
                next: IncidentSnapshot {
                    status: next_status,
                    version: current.version.saturating_add(1),
                    acknowledged: current.acknowledged,
                    resolved_at_set: next_status == IncidentStatus::Resolved,
                    escalated: current.escalated,
                },
                persist_incident: true,
                resolved_at_op,
                side_effect,
            })
        }
        IncidentCommand::Acknowledge => {
            if current.acknowledged || !current.status.is_open() {
                return Ok(IncidentTransition {
                    next: current,
                    persist_incident: false,
                    resolved_at_op: ResolvedAtOp::Keep,
                    side_effect: None,
                });
            }

            Ok(IncidentTransition {
                next: IncidentSnapshot {
                    acknowledged: true,
                    version: current.version.saturating_add(1),
                    ..current
                },
                persist_incident: true,
                resolved_at_op: ResolvedAtOp::Keep,
                side_effect: None,
            })
        }
        IncidentCommand::AutoResolve => {
            if !current.status.is_open() {
                return Ok(IncidentTransition {
                    next: current,
                    persist_incident: false,
                    resolved_at_op: ResolvedAtOp::Keep,
                    side_effect: None,
                });
            }

            Ok(IncidentTransition {
                next: IncidentSnapshot {
                    status: IncidentStatus::Resolved,
                    version: current.version.saturating_add(1),
                    resolved_at_set: true,
                    ..current
                },
                persist_incident: true,
                resolved_at_op: ResolvedAtOp::SetNow,
                side_effect: Some(IncidentSideEffect::DispatchResolvedWebhook),
            })
        }
        IncidentCommand::Escalate => {
            if current.escalated || current.acknowledged || !current.status.is_open() {
                return Ok(IncidentTransition {
                    next: current,
                    persist_incident: false,
                    resolved_at_op: ResolvedAtOp::Keep,
                    side_effect: None,
                });
            }

            Ok(IncidentTransition {
                next: IncidentSnapshot {
                    escalated: true,
                    ..current
                },
                persist_incident: false,
                resolved_at_op: ResolvedAtOp::Keep,
                side_effect: Some(IncidentSideEffect::DispatchEscalation),
            })
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MonitorStatus {
    Pending,
    Up,
    Degraded,
    Down,
}

impl MonitorStatus {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "up" => Self::Up,
            "degraded" => Self::Degraded,
            "down" => Self::Down,
            _ => Self::Pending,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Up => "up",
            Self::Degraded => "degraded",
            Self::Down => "down",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MonitorSnapshot {
    pub status: MonitorStatus,
    pub consecutive_failures: i64,
    pub enabled: bool,
    pub has_open_incident: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ProbeOutcome {
    /// Scheduled HTTP check returned expected status.
    ScheduledUp,
    /// Scheduled HTTP check failed (network error or unexpected status).
    ScheduledDown,
    /// Inbound signed heartbeat reported the monitor healthy.
    HeartbeatUp,
    /// Manual "Run check now" returned expected status.
    ManualUp,
    /// Manual "Run check now" returned unexpected HTTP status.
    ManualDegraded,
    /// Manual "Run check now" failed to connect.
    ManualDown,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MonitorIncidentEffect {
    None,
    OpenAutoIncident,
    AutoResolveOpenIncidents,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MonitorProbeTransition {
    pub record_check: bool,
    pub next_status: MonitorStatus,
    pub next_consecutive_failures: i64,
    pub next_enabled: bool,
    pub auto_paused: bool,
    pub incident_effect: MonitorIncidentEffect,
}

/// Pure monitor-probe transition deciding check recording, auto-pause, and
/// whether an automated incident should open or auto-resolve.
pub fn apply_monitor_probe(
    current: MonitorSnapshot,
    outcome: ProbeOutcome,
) -> MonitorProbeTransition {
    let was_unhealthy = matches!(
        current.status,
        MonitorStatus::Down | MonitorStatus::Degraded
    );

    match outcome {
        ProbeOutcome::ScheduledUp => {
            if !current.enabled {
                return MonitorProbeTransition {
                    record_check: false,
                    next_status: current.status,
                    next_consecutive_failures: current.consecutive_failures,
                    next_enabled: false,
                    auto_paused: false,
                    incident_effect: MonitorIncidentEffect::None,
                };
            }
            MonitorProbeTransition {
                record_check: true,
                next_status: MonitorStatus::Up,
                next_consecutive_failures: 0,
                next_enabled: true,
                auto_paused: false,
                incident_effect: if was_unhealthy && current.has_open_incident {
                    MonitorIncidentEffect::AutoResolveOpenIncidents
                } else {
                    MonitorIncidentEffect::None
                },
            }
        }
        ProbeOutcome::ScheduledDown => {
            if !current.enabled {
                return MonitorProbeTransition {
                    record_check: false,
                    next_status: current.status,
                    next_consecutive_failures: current.consecutive_failures,
                    next_enabled: false,
                    auto_paused: false,
                    incident_effect: MonitorIncidentEffect::None,
                };
            }
            let next_failures = current.consecutive_failures.saturating_add(1);
            let auto_paused = next_failures >= AUTO_PAUSE_FAILURE_THRESHOLD;
            MonitorProbeTransition {
                record_check: true,
                next_status: MonitorStatus::Down,
                next_consecutive_failures: next_failures,
                next_enabled: !auto_paused,
                auto_paused,
                incident_effect: if next_failures >= AUTO_OPEN_FAILURE_THRESHOLD
                    && !current.has_open_incident
                {
                    MonitorIncidentEffect::OpenAutoIncident
                } else {
                    MonitorIncidentEffect::None
                },
            }
        }
        ProbeOutcome::HeartbeatUp | ProbeOutcome::ManualUp => MonitorProbeTransition {
            record_check: true,
            next_status: MonitorStatus::Up,
            next_consecutive_failures: 0,
            next_enabled: current.enabled,
            auto_paused: false,
            incident_effect: if was_unhealthy && current.has_open_incident {
                MonitorIncidentEffect::AutoResolveOpenIncidents
            } else {
                MonitorIncidentEffect::None
            },
        },
        ProbeOutcome::ManualDegraded => MonitorProbeTransition {
            record_check: true,
            next_status: MonitorStatus::Degraded,
            next_consecutive_failures: current.consecutive_failures.saturating_add(1),
            next_enabled: current.enabled,
            auto_paused: false,
            incident_effect: MonitorIncidentEffect::None,
        },
        ProbeOutcome::ManualDown => MonitorProbeTransition {
            record_check: true,
            next_status: MonitorStatus::Down,
            next_consecutive_failures: current.consecutive_failures.saturating_add(1),
            next_enabled: current.enabled,
            auto_paused: false,
            incident_effect: MonitorIncidentEffect::None,
        },
    }
}
