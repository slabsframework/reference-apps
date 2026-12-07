-- Scope incidents, subscribers, and status monitor lookups by organization so
-- each organization has an isolated dashboard, incident list, and alert list.

ALTER TABLE status_incidents ADD COLUMN organization_id TEXT NOT NULL DEFAULT 'org_beacon';

UPDATE status_incidents
SET organization_id = COALESCE(
    (SELECT m.organization_id FROM monitors m WHERE m.id = status_incidents.monitor_id),
    'org_beacon'
);

CREATE INDEX idx_status_incidents_org_updated_id
    ON status_incidents (organization_id, updated_at DESC, id DESC);

CREATE INDEX idx_status_incidents_org_ongoing_updated_id
    ON status_incidents (organization_id, updated_at DESC, id DESC)
    WHERE status != 'resolved';

CREATE INDEX idx_monitors_org_enabled_position
    ON monitors (organization_id, enabled, position ASC, id ASC);

CREATE TABLE subscribers_new (
    id TEXT PRIMARY KEY NOT NULL,
    organization_id TEXT NOT NULL DEFAULT 'org_beacon',
    email TEXT NOT NULL,
    confirmed INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    confirmed_at TEXT,
    invitation_sent_at TEXT,
    UNIQUE (organization_id, email)
);

INSERT INTO subscribers_new (
    id, organization_id, email, confirmed, created_at, confirmed_at, invitation_sent_at
)
SELECT id, 'org_beacon', email, confirmed, created_at, confirmed_at, invitation_sent_at
FROM subscribers;

DROP TABLE subscribers;
ALTER TABLE subscribers_new RENAME TO subscribers;

CREATE INDEX idx_subscribers_org_confirmed
    ON subscribers (organization_id, confirmed, created_at DESC);
