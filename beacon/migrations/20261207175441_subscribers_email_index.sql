-- Migration: subscribers_email_index
-- Index subscribers by email so the Account page can list all organizations a user is subscribed to.

CREATE INDEX IF NOT EXISTS idx_subscribers_email
    ON subscribers (email);
