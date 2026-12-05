-- Indexes for sorting incidents by last updated timestamp and filtering ongoing incidents.

CREATE INDEX IF NOT EXISTS idx_status_incidents_updated_id
    ON status_incidents (updated_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_status_incidents_ongoing_updated_id
    ON status_incidents (updated_at DESC, id DESC)
    WHERE status != 'resolved';
