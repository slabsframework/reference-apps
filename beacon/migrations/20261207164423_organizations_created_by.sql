-- Track which user created an organization so each user can create at most one.

ALTER TABLE organizations ADD COLUMN created_by TEXT;

UPDATE organizations
SET created_by = (
    SELECT m.user_id
    FROM organization_members m
    WHERE m.organization_id = organizations.id
      AND m.role = 'admin'
      AND NOT EXISTS (
          SELECT 1
          FROM organizations o2
          JOIN organization_members m2 ON m2.organization_id = o2.id
          WHERE o2.id != 'org_beacon'
            AND m2.user_id = m.user_id
            AND m2.role = 'admin'
            AND (
                o2.created_at < organizations.created_at
                OR (o2.created_at = organizations.created_at AND o2.id < organizations.id)
            )
      )
    ORDER BY m.created_at ASC, m.user_id ASC
    LIMIT 1
)
WHERE id != 'org_beacon' AND created_by IS NULL;

CREATE UNIQUE INDEX idx_organizations_created_by
    ON organizations (created_by)
    WHERE created_by IS NOT NULL;
