-- Ensure deleting an organization always cascades deletion of every domain record
-- associated with that organization (monitors -> check_results, status_incidents -> FTS,
-- subscribers, and branding settings) while preserving member user accounts.
-- Framework-owned tables (slabs_webhooks, slabs_idempotency_keys, slabs_cache, slabs_blobs)
-- are cleaned up in the shared application helper `delete_organization_in_tx`.

CREATE TRIGGER trg_organizations_ad AFTER DELETE ON organizations BEGIN
    DELETE FROM monitors WHERE organization_id = old.id;
    DELETE FROM status_incidents WHERE organization_id = old.id;
    DELETE FROM subscribers WHERE organization_id = old.id;
    DELETE FROM settings
    WHERE id = CASE WHEN old.id = 'org_beacon' THEN 'default' ELSE old.id END;
END;
