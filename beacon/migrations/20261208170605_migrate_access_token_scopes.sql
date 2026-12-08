-- Move organization bindings onto slabs_access_tokens.scope (added in Slabs 0.20)
-- and drop the now-redundant organization_access_tokens side table.
UPDATE slabs_access_tokens
SET scope = (
    SELECT organization_id
    FROM organization_access_tokens
    WHERE token_id = slabs_access_tokens.id
)
WHERE scope IS NULL
  AND id IN (SELECT token_id FROM organization_access_tokens);

DROP TABLE organization_access_tokens;
