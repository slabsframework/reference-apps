-- Idempotent development seed data for Writebook, applied via `slabs db seed`.
INSERT OR IGNORE INTO accounts (id, name, join_code, custom_styles)
VALUES ('acc_seed_writebook', 'Writebook Demo Press', 'WRITEBOOK-DEMO', '');

INSERT OR IGNORE INTO users (id, name, email, password_hash, role, active)
VALUES (
    'usr_seed_admin',
    'Demo Editor',
    'editor@writebook.local',
    '$argon2id$v=19$m=19456,t=2,p=1$c2VlZGVkc2FsdDEyMzQ1Ng$seeded-placeholder-use-first-run-or-reset',
    'admin',
    1
);

INSERT OR IGNORE INTO books (id, title, subtitle, author, slug, theme, published, everyone_access)
VALUES (
    'bok_seed_handbook',
    'The Slabs Handbook',
    'Parallel Transaction Scripts in Rust',
    'Demo Editor',
    'the-slabs-handbook',
    'blue',
    1,
    1
);

INSERT OR IGNORE INTO accesses (user_id, book_id, level)
VALUES ('usr_seed_admin', 'bok_seed_handbook', 'editor');
