-- Idempotent development seed data for Campfire, applied via `slabs db seed`.
INSERT OR IGNORE INTO accounts (id, name, join_code)
VALUES ('acc_seed_campfire', 'Campfire Demo', 'CAMPFIRE-DEMO');

INSERT OR IGNORE INTO users (id, account_id, handle, name, email, password_hash, role)
VALUES (
    'usr_seed_admin',
    'acc_seed_campfire',
    'admin',
    'Demo Admin',
    'admin@campfire.local',
    '$argon2id$v=19$m=19456,t=2,p=1$c2VlZGVkc2FsdDEyMzQ1Ng$seeded-placeholder-use-setup-or-reset',
    'admin'
);

INSERT OR IGNORE INTO rooms (id, account_id, name, kind, creator_id)
VALUES
    ('rm_seed_general', 'acc_seed_campfire', 'General', 'open', 'usr_seed_admin'),
    ('rm_seed_random', 'acc_seed_campfire', 'Watercooler', 'open', 'usr_seed_admin');

INSERT OR IGNORE INTO memberships (id, room_id, user_id, involvement)
VALUES
    ('mem_seed_general', 'rm_seed_general', 'usr_seed_admin', 'everything'),
    ('mem_seed_random', 'rm_seed_random', 'usr_seed_admin', 'everything');
