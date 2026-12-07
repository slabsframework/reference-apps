ALTER TABLE users ADD COLUMN email_verified_at TEXT;

-- Only an accepted invitation proves that an existing account holder controls the inbox. Other
-- existing accounts stay unverified, so the owner's first email sign-in code can still reclaim an
-- account that someone else registered with their address.
UPDATE users
SET email_verified_at = (
    SELECT MIN(i.accepted_at)
    FROM organization_invitations i
    WHERE lower(i.email) = lower(users.email) AND i.accepted_at IS NOT NULL
)
WHERE email_verified_at IS NULL;

CREATE INDEX idx_subscribers_unconfirmed_created
    ON subscribers (created_at)
    WHERE confirmed = 0;
