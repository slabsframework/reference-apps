-- Production query-plan indexes (verified by `slabs check --strict-explain`).
CREATE INDEX IF NOT EXISTS idx_books_cover_blob
    ON books(cover_blob_id)
    WHERE cover_blob_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_books_updated
    ON books(updated_at DESC, id DESC);
