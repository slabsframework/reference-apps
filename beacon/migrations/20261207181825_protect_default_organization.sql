-- The default Beacon Probes organization (org_beacon) backs the public status
-- page and default settings and must never be deleted or re-keyed.

CREATE TRIGGER IF NOT EXISTS trg_organizations_protect_default_delete
BEFORE DELETE ON organizations
WHEN old.id = 'org_beacon'
BEGIN
    SELECT RAISE(ABORT, 'The default Beacon Probes organization cannot be deleted.');
END;

CREATE TRIGGER IF NOT EXISTS trg_organizations_protect_default_id_update
BEFORE UPDATE OF id ON organizations
WHEN old.id = 'org_beacon' AND new.id != 'org_beacon'
BEGIN
    SELECT RAISE(ABORT, 'The default Beacon Probes organization ID cannot be changed.');
END;
