-- Production query-plan indexes (verified by `slabs check --strict-explain`).
CREATE INDEX IF NOT EXISTS idx_rooms_account_kind
    ON rooms(account_id, kind, created_at ASC);

CREATE INDEX IF NOT EXISTS idx_messages_attachment_blob
    ON messages(attachment_blob_id)
    WHERE attachment_blob_id IS NOT NULL;
