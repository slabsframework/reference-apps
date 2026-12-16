-- Index users by account_id so open-room creation can enroll existing workspace members without a full table scan.
CREATE INDEX IF NOT EXISTS idx_users_account ON users(account_id);
