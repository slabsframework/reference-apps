-- Production query-plan indexes (verified by `slabs check --strict-explain`).
CREATE INDEX IF NOT EXISTS idx_boards_account_access
    ON boards(account_id, all_access, created_at ASC);

CREATE INDEX IF NOT EXISTS idx_cards_status_active
    ON cards(status, last_active_at);

CREATE INDEX IF NOT EXISTS idx_accesses_board_involvement
    ON accesses(board_id, involvement, user_id);
