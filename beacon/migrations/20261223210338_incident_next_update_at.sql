-- When the team promised the next public update on an open incident.
-- NULL means no promise. Posting an update replaces it, and resolving clears it.
ALTER TABLE status_incidents ADD COLUMN next_update_at TEXT;
