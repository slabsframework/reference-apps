//! Pure state-transition core for Beacon Probes' monitor-to-incident lifecycle.
//!
//! Shared across HTTP handlers, background monitor sweeps, and the Stateright
//! formal model in `tests/formal_incident_lifecycle.rs`.

/// Consecutive failed scheduled checks required before opening an automated incident.
pub const AUTO_OPEN_FAILURE_THRESHOLD: i64 = 2;

/// Consecutive failed scheduled checks after which a monitor pauses automatically.
pub const AUTO_PAUSE_FAILURE_THRESHOLD: i64 = 60;

/// Seconds a recovering monitor must stay green before auto-resolving an open incident.
pub const RECOVERY_DEBOUNCE_SECS: i64 = 300;

/// Lead time before a scheduled maintenance window starts suppressing outage alerts.
pub const MAINTENANCE_SUPPRESSION_LEAD_SECS: i64 = 60;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IncidentStatus {
    Down,
    Degraded,
    Resolved,
}

impl IncidentStatus {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "down" | "investigating" | "identified" => Some(Self::Down),
            "degraded" | "monitoring" => Some(Self::Degraded),
            "resolved" => Some(Self::Resolved),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Degraded => "degraded",
            Self::Resolved => "resolved",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Down => "Down",
            Self::Degraded => "Degraded",
            Self::Resolved => "Resolved",
        }
    }

    pub const fn is_open(self) -> bool {
        !matches!(self, Self::Resolved)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct IncidentSnapshot {
    pub status: IncidentStatus,
    pub acknowledged: bool,
    pub resolved_at_set: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IncidentCommand {
    /// Teammate appends a new timeline update with the next status.
    PostUpdate { next_status: IncidentStatus },
    /// Operator acknowledges an open incident from email or UI.
    Acknowledge,
    /// Monitor recovered via probe, manual check, or heartbeat ping.
    AutoResolve,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ResolvedAtOp {
    Keep,
    SetNow,
    Clear,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IncidentSideEffect {
    DispatchUpdatedWebhook,
    DispatchResolvedWebhook,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct IncidentTransition {
    pub next: IncidentSnapshot,
    pub persist_incident: bool,
    pub resolved_at_op: ResolvedAtOp,
    pub side_effect: Option<IncidentSideEffect>,
}

/// Pure append-only incident transition function shared by production slabs and Stateright.
pub fn apply(current: IncidentSnapshot, cmd: IncidentCommand) -> IncidentTransition {
    match cmd {
        IncidentCommand::PostUpdate { next_status } => {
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
            IncidentTransition {
                next: IncidentSnapshot {
                    status: next_status,
                    acknowledged: current.acknowledged,
                    resolved_at_set: next_status == IncidentStatus::Resolved,
                },
                persist_incident: true,
                resolved_at_op,
                side_effect,
            }
        }
        IncidentCommand::Acknowledge => {
            if current.acknowledged || !current.status.is_open() {
                return IncidentTransition {
                    next: current,
                    persist_incident: false,
                    resolved_at_op: ResolvedAtOp::Keep,
                    side_effect: None,
                };
            }
            IncidentTransition {
                next: IncidentSnapshot {
                    acknowledged: true,
                    ..current
                },
                persist_incident: true,
                resolved_at_op: ResolvedAtOp::Keep,
                side_effect: None,
            }
        }
        IncidentCommand::AutoResolve => {
            if !current.status.is_open() {
                return IncidentTransition {
                    next: current,
                    persist_incident: false,
                    resolved_at_op: ResolvedAtOp::Keep,
                    side_effect: None,
                };
            }
            IncidentTransition {
                next: IncidentSnapshot {
                    status: IncidentStatus::Resolved,
                    resolved_at_set: true,
                    ..current
                },
                persist_incident: true,
                resolved_at_op: ResolvedAtOp::SetNow,
                side_effect: Some(IncidentSideEffect::DispatchResolvedWebhook),
            }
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
    pub in_maintenance: bool,
    pub recovery_ready: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ProbeOutcome {
    ScheduledUp,
    ScheduledDown,
    HeartbeatUp,
    ManualUp,
    ManualDegraded,
    ManualDown,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MonitorIncidentEffect {
    None,
    OpenAutoIncident,
    MarkRecovering,
    ClearRecovery,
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

/// Pure monitor-probe transition deciding check recording, auto-pause, recovery
/// debounce, and whether an automated incident opens or resolves (suppressed during maintenance).
pub fn apply_monitor_probe(
    current: MonitorSnapshot,
    outcome: ProbeOutcome,
) -> MonitorProbeTransition {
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
            let incident_effect = if !current.has_open_incident {
                MonitorIncidentEffect::None
            } else if current.in_maintenance {
                MonitorIncidentEffect::ClearRecovery
            } else if current.recovery_ready {
                MonitorIncidentEffect::AutoResolveOpenIncidents
            } else {
                MonitorIncidentEffect::MarkRecovering
            };
            MonitorProbeTransition {
                record_check: true,
                next_status: MonitorStatus::Up,
                next_consecutive_failures: 0,
                next_enabled: true,
                auto_paused: false,
                incident_effect,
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
            let should_open = next_failures >= AUTO_OPEN_FAILURE_THRESHOLD
                && !current.has_open_incident
                && !current.in_maintenance;
            let incident_effect = if should_open {
                MonitorIncidentEffect::OpenAutoIncident
            } else if current.has_open_incident {
                MonitorIncidentEffect::ClearRecovery
            } else {
                MonitorIncidentEffect::None
            };
            MonitorProbeTransition {
                record_check: true,
                next_status: MonitorStatus::Down,
                next_consecutive_failures: next_failures,
                next_enabled: !auto_paused,
                auto_paused,
                incident_effect,
            }
        }
        ProbeOutcome::HeartbeatUp | ProbeOutcome::ManualUp => MonitorProbeTransition {
            record_check: true,
            next_status: MonitorStatus::Up,
            next_consecutive_failures: 0,
            next_enabled: current.enabled,
            auto_paused: false,
            incident_effect: if current.has_open_incident && !current.in_maintenance {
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
            incident_effect: if current.has_open_incident {
                MonitorIncidentEffect::ClearRecovery
            } else {
                MonitorIncidentEffect::None
            },
        },
        ProbeOutcome::ManualDown => MonitorProbeTransition {
            record_check: true,
            next_status: MonitorStatus::Down,
            next_consecutive_failures: current.consecutive_failures.saturating_add(1),
            next_enabled: current.enabled,
            auto_paused: false,
            incident_effect: if current.has_open_incident {
                MonitorIncidentEffect::ClearRecovery
            } else {
                MonitorIncidentEffect::None
            },
        },
    }
}
