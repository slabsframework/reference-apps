-- Require an explicit workspace join code when adding new users to an existing account.
ALTER TABLE accounts ADD COLUMN join_code TEXT NOT NULL DEFAULT '';
