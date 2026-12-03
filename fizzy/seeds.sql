-- Idempotent development seed data for Fizzy, applied via `slabs db seed`.
INSERT OR IGNORE INTO accounts (id, name, cards_count, auto_postpone_days, join_code)
VALUES ('acc_seed_fizzy', 'Fizzy Demo', 0, 30, 'join_fizzy_demo');

INSERT OR IGNORE INTO users (id, account_id, handle, name, email, role)
VALUES ('usr_seed_admin', 'acc_seed_fizzy', 'admin', 'Demo Admin', 'admin@fizzy.local', 'admin');

INSERT OR IGNORE INTO boards (id, account_id, creator_id, name, all_access)
VALUES ('brd_seed_product', 'acc_seed_fizzy', 'usr_seed_admin', 'Product', 1);

INSERT OR IGNORE INTO columns (id, account_id, board_id, name, color, position)
VALUES
    ('col_seed_up_next', 'acc_seed_fizzy', 'brd_seed_product', 'Up Next', '#7aa2f7', 1),
    ('col_seed_in_progress', 'acc_seed_fizzy', 'brd_seed_product', 'In Progress', '#e0af68', 2),
    ('col_seed_done', 'acc_seed_fizzy', 'brd_seed_product', 'Done', '#9ece6a', 3);
