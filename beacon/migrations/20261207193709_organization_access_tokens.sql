-- Bind every personal access token to the organization it was created in.
-- Bearer requests act only inside that organization. Revoking the token drops
-- the binding, and deleting the organization drops it too.
CREATE TABLE organization_access_tokens (
    token_id TEXT PRIMARY KEY NOT NULL REFERENCES slabs_access_tokens(id) ON DELETE CASCADE,
    organization_id TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE
);

CREATE INDEX idx_organization_access_tokens_organization
    ON organization_access_tokens(organization_id);

-- Bearer requests carry no organization cookie, so tokens issued before this
-- migration acted in their owner's first membership. Bind them there to keep
-- existing scripts working in the organization they already reach.
INSERT INTO organization_access_tokens (token_id, organization_id)
SELECT t.id,
       (SELECT m.organization_id
        FROM organization_members m
        WHERE m.user_id = t.user_id
        ORDER BY m.created_at ASC, m.organization_id ASC
        LIMIT 1)
FROM slabs_access_tokens t
WHERE EXISTS (SELECT 1 FROM organization_members m WHERE m.user_id = t.user_id);
