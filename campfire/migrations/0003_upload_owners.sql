-- Track blob upload ownership so download and attachment endpoints can enforce IDOR protection.

CREATE TABLE IF NOT EXISTS upload_owners (
    blob_id TEXT PRIMARY KEY NOT NULL REFERENCES slabs_blobs(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_upload_owners_account_user ON upload_owners(account_id, user_id);
