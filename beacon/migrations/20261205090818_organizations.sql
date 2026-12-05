-- Organizations own monitors and memberships. Existing rows stay on the
-- default organization so current installs and tests keep working.

CREATE TABLE organizations (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    slug TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);

INSERT INTO organizations (id, name, slug, created_at)
VALUES ('org_beacon', 'Beacon', 'beacon', '2026-12-05T00:00:00Z');

CREATE TABLE organization_members (
    organization_id TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('admin', 'member')),
    created_at TEXT NOT NULL,
    PRIMARY KEY (organization_id, user_id)
);

CREATE INDEX idx_organization_members_user
    ON organization_members (user_id, created_at);

INSERT INTO organization_members (organization_id, user_id, role, created_at)
SELECT 'org_beacon', id,
       CASE WHEN role = 'admin' THEN 'admin' ELSE 'member' END,
       created_at
FROM users;

CREATE TABLE organization_invitations (
    id TEXT PRIMARY KEY NOT NULL,
    organization_id TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    email TEXT NOT NULL,
    invited_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    accepted_at TEXT,
    UNIQUE (organization_id, email)
);

CREATE INDEX idx_organization_invitations_pending
    ON organization_invitations (organization_id, email)
    WHERE accepted_at IS NULL;

-- SQLite 3.46, with foreign_keys ON, rejects ADD COLUMN ... REFERENCES ...
-- DEFAULT when the table already has rows ("Cannot add a REFERENCES column
-- with non-NULL default value"). A NOT NULL default still places existing
-- monitors on the default organization, and new installs stay compatible
-- with a binary that does not yet write organization_id.
ALTER TABLE monitors ADD COLUMN organization_id TEXT NOT NULL DEFAULT 'org_beacon';

CREATE INDEX idx_monitors_org_position
    ON monitors (organization_id, position ASC, id ASC);
