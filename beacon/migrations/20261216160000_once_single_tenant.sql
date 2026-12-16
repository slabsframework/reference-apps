-- Transition Beacon Probes from multi-tenant organizations to a single-tenant ONCE app.
-- Preserves the default instance ('org_beacon') monitors, checks, incidents, subscribers,
-- and branding settings while dropping extra organizations, passwords, and FTS5 tables.

DROP TRIGGER IF EXISTS trg_organizations_ad;
DROP TRIGGER IF EXISTS trg_organizations_protect_default_delete;
DROP TRIGGER IF EXISTS trg_organizations_protect_default_id_update;

DROP TRIGGER IF EXISTS trg_status_incidents_ai;
DROP TRIGGER IF EXISTS trg_status_incidents_ad;
DROP TRIGGER IF EXISTS trg_status_incidents_au;
DROP TABLE IF EXISTS status_incidents_fts;

DELETE FROM monitors WHERE organization_id != 'org_beacon';
DELETE FROM status_incidents WHERE organization_id != 'org_beacon';
DELETE FROM subscribers WHERE organization_id != 'org_beacon';
DELETE FROM settings WHERE id != 'default';
DELETE FROM users
WHERE id NOT IN (
    SELECT user_id FROM organization_members WHERE organization_id = 'org_beacon'
);

DROP INDEX IF EXISTS idx_monitors_org_enabled_position;
DROP INDEX IF EXISTS idx_monitors_org_position;
DROP INDEX IF EXISTS idx_status_incidents_org_ongoing_updated_id;
DROP INDEX IF EXISTS idx_status_incidents_org_updated_id;
DROP INDEX IF EXISTS idx_subscribers_org_confirmed;
DROP INDEX IF EXISTS idx_organization_invitations_pending;
DROP INDEX IF EXISTS idx_organization_members_user;
DROP INDEX IF EXISTS idx_organizations_created_by;

DROP TABLE IF EXISTS organization_invitations;
DROP TABLE IF EXISTS organization_members;
DROP TABLE IF EXISTS organizations;

-- Clean single-tenant users table (passwordless 6-digit email codes, flat team).
CREATE TABLE users_once (
    id TEXT PRIMARY KEY NOT NULL,
    email TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL
);

INSERT OR IGNORE INTO users_once (id, email, name, created_at)
SELECT id, email, name, created_at FROM users;

DROP TABLE users;
ALTER TABLE users_once RENAME TO users;

-- Add reusable shareable team join code to instance settings.
ALTER TABLE settings ADD COLUMN join_code TEXT;

-- Remove organization_id from monitors and add simple unguessable ping URL tokens.
ALTER TABLE monitors DROP COLUMN organization_id;
ALTER TABLE monitors ADD COLUMN ping_token_hash TEXT;
ALTER TABLE monitors ADD COLUMN ping_token_enc TEXT;

CREATE UNIQUE INDEX IF NOT EXISTS idx_monitors_ping_token_hash
    ON monitors (ping_token_hash)
    WHERE ping_token_hash IS NOT NULL;

-- Remove organization_id from status_incidents and normalize to 3 plain states: down, degraded, resolved.
ALTER TABLE status_incidents DROP COLUMN organization_id;

UPDATE status_incidents
SET status = CASE
    WHEN status = 'resolved' THEN 'resolved'
    WHEN severity = 'minor' THEN 'degraded'
    ELSE 'down'
END;

-- Append-only incident update timeline.
CREATE TABLE IF NOT EXISTS incident_updates (
    id TEXT PRIMARY KEY NOT NULL,
    incident_id TEXT NOT NULL REFERENCES status_incidents(id) ON DELETE CASCADE,
    status TEXT NOT NULL CHECK (status IN ('down', 'degraded', 'resolved')),
    body_md TEXT NOT NULL,
    author_name TEXT NOT NULL DEFAULT 'Beacon Probes',
    created_by TEXT,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_incident_updates_incident_created
    ON incident_updates (incident_id, created_at ASC, id ASC);

INSERT OR IGNORE INTO incident_updates (id, incident_id, status, body_md, author_name, created_by, created_at)
SELECT
    'upd_' || substr(id, 5),
    id,
    status,
    body_md,
    'Beacon Probes',
    created_by,
    created_at
FROM status_incidents;

-- Scheduled maintenance windows.
CREATE TABLE IF NOT EXISTS maintenances (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    body_md TEXT NOT NULL DEFAULT '',
    starts_at TEXT NOT NULL,
    ends_at TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'scheduled' CHECK (status IN ('scheduled', 'in_progress', 'completed')),
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_maintenances_status_starts
    ON maintenances (status, starts_at ASC, id ASC);

-- Direct email invitations alongside the shareable join link.
CREATE TABLE IF NOT EXISTS team_invitations (
    id TEXT PRIMARY KEY NOT NULL,
    email TEXT NOT NULL UNIQUE,
    invited_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    accepted_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_team_invitations_pending
    ON team_invitations (email)
    WHERE accepted_at IS NULL;

-- Rebuild subscribers without organization_id.
CREATE TABLE subscribers_once (
    id TEXT PRIMARY KEY NOT NULL,
    email TEXT NOT NULL UNIQUE,
    confirmed INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    confirmed_at TEXT,
    invitation_sent_at TEXT
);

INSERT OR IGNORE INTO subscribers_once (id, email, confirmed, created_at, confirmed_at, invitation_sent_at)
SELECT id, email, confirmed, created_at, confirmed_at, invitation_sent_at FROM subscribers;

DROP TABLE subscribers;
ALTER TABLE subscribers_once RENAME TO subscribers;

CREATE INDEX IF NOT EXISTS idx_subscribers_confirmed
    ON subscribers (confirmed, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_subscribers_unconfirmed_created
    ON subscribers (created_at)
    WHERE confirmed = 0;
