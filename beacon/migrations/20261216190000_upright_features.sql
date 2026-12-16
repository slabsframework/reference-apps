-- Upright-inspired capabilities for Beacon Probes:
-- - Probe types (http, smtp, mcp)
-- - Recovery debounce timestamp on status_incidents
-- - Plain-text failure diagnostic snippets on check_results
-- - Daily uptime rollups for 30-day status history & asymmetric check retention
-- - Multi-service incidents and service-scoped maintenance windows

ALTER TABLE monitors ADD COLUMN probe_type TEXT NOT NULL DEFAULT 'http';

ALTER TABLE status_incidents ADD COLUMN recovery_started_at TEXT;

ALTER TABLE check_results ADD COLUMN response_snippet TEXT;

CREATE TABLE daily_uptimes (
    monitor_id TEXT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    day TEXT NOT NULL,
    up_checks INTEGER NOT NULL DEFAULT 0,
    total_checks INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (monitor_id, day)
);

CREATE INDEX idx_daily_uptimes_monitor_day
    ON daily_uptimes (monitor_id, day DESC);

CREATE INDEX idx_check_results_status_checked
    ON check_results (status, checked_at DESC);

CREATE TABLE incident_monitors (
    incident_id TEXT NOT NULL REFERENCES status_incidents(id) ON DELETE CASCADE,
    monitor_id TEXT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    PRIMARY KEY (incident_id, monitor_id)
);

CREATE INDEX idx_incident_monitors_monitor
    ON incident_monitors (monitor_id, incident_id);

INSERT OR IGNORE INTO incident_monitors (incident_id, monitor_id)
SELECT id, monitor_id FROM status_incidents WHERE monitor_id IS NOT NULL;

CREATE TABLE maintenance_monitors (
    maintenance_id TEXT NOT NULL REFERENCES maintenances(id) ON DELETE CASCADE,
    monitor_id TEXT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    PRIMARY KEY (maintenance_id, monitor_id)
);

CREATE INDEX idx_maintenance_monitors_monitor
    ON maintenance_monitors (monitor_id, maintenance_id);

CREATE INDEX idx_incident_updates_human_status_created
    ON incident_updates (status, created_at DESC)
    WHERE created_by IS NOT NULL;
