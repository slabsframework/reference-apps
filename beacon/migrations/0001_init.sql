-- Beacon domain schema: uptime monitors, check history, status incidents (with FTS5 & optimistic locking),
-- subscribers, inbound heartbeat secrets, and branding settings.

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY NOT NULL,
    email TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'member',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    id TEXT PRIMARY KEY NOT NULL,
    site_name TEXT NOT NULL DEFAULT 'Beacon Status',
    tagline TEXT NOT NULL DEFAULT 'Real-time service health and incident updates.',
    logo_blob_id TEXT,
    updated_at TEXT NOT NULL
);

INSERT OR IGNORE INTO settings (id, site_name, tagline, logo_blob_id, updated_at)
VALUES ('default', 'Beacon Status', 'Real-time service health and incident updates.', NULL, '2026-01-01T00:00:00.000000Z');

CREATE TABLE IF NOT EXISTS monitors (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    slug TEXT NOT NULL UNIQUE,
    url TEXT NOT NULL,
    method TEXT NOT NULL DEFAULT 'GET',
    expected_status INTEGER NOT NULL DEFAULT 200,
    interval_secs INTEGER NOT NULL DEFAULT 60,
    auth_header_enc TEXT,
    heartbeat_secret_enc TEXT,
    position REAL NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    last_status_code INTEGER,
    last_latency_ms INTEGER,
    last_checked_at TEXT,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_monitors_position ON monitors (position ASC, id ASC);
CREATE INDEX IF NOT EXISTS idx_monitors_enabled_position ON monitors (enabled, position ASC, id ASC);
CREATE INDEX IF NOT EXISTS idx_monitors_created_by ON monitors (created_by);

CREATE TABLE IF NOT EXISTS check_results (
    id TEXT PRIMARY KEY NOT NULL,
    monitor_id TEXT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    status TEXT NOT NULL,
    status_code INTEGER,
    latency_ms INTEGER NOT NULL,
    error_message TEXT,
    checked_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_check_results_monitor_checked ON check_results (monitor_id, checked_at DESC);
CREATE INDEX IF NOT EXISTS idx_check_results_monitor_id ON check_results (monitor_id, id DESC);
CREATE INDEX IF NOT EXISTS idx_check_results_checked_at ON check_results (checked_at);

CREATE TABLE IF NOT EXISTS status_incidents (
    id TEXT PRIMARY KEY NOT NULL,
    monitor_id TEXT REFERENCES monitors(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    slug TEXT NOT NULL,
    severity TEXT NOT NULL DEFAULT 'major',
    status TEXT NOT NULL DEFAULT 'investigating',
    body_md TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    acknowledged_by TEXT,
    acknowledged_at TEXT,
    resolved_at TEXT,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_status_incidents_status_created ON status_incidents (status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_status_incidents_monitor_status ON status_incidents (monitor_id, status);
CREATE INDEX IF NOT EXISTS idx_status_incidents_id_desc ON status_incidents (id DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS status_incidents_fts USING fts5(
    incident_id UNINDEXED,
    title,
    body_md
);

CREATE TRIGGER IF NOT EXISTS trg_status_incidents_ai AFTER INSERT ON status_incidents BEGIN
    INSERT INTO status_incidents_fts (incident_id, title, body_md)
    VALUES (new.id, new.title, new.body_md);
END;

CREATE TRIGGER IF NOT EXISTS trg_status_incidents_ad AFTER DELETE ON status_incidents BEGIN
    DELETE FROM status_incidents_fts WHERE incident_id = old.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_status_incidents_au AFTER UPDATE OF title, body_md ON status_incidents BEGIN
    DELETE FROM status_incidents_fts WHERE incident_id = old.id;
    INSERT INTO status_incidents_fts (incident_id, title, body_md)
    VALUES (new.id, new.title, new.body_md);
END;

CREATE TABLE IF NOT EXISTS subscribers (
    id TEXT PRIMARY KEY NOT NULL,
    email TEXT NOT NULL UNIQUE,
    confirmed INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    confirmed_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_subscribers_confirmed ON subscribers (confirmed, created_at DESC);
