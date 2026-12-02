-- Writebook domain schema (inspired by basecamp/writebook)
-- Note: Framework system tables (slabs_sessions, slabs_magic_links, slabs_access_tokens,
-- slabs_jobs, slabs_cache, slabs_mail_outbox, slabs_blobs, slabs_webhooks, slabs_webhook_deliveries)
-- are managed automatically by slabs-db on boot.

CREATE TABLE IF NOT EXISTS accounts (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    join_code TEXT NOT NULL UNIQUE,
    custom_styles TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    email TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'member', -- admin | member
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE IF NOT EXISTS books (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    subtitle TEXT NOT NULL DEFAULT '',
    author TEXT NOT NULL DEFAULT '',
    slug TEXT NOT NULL,
    theme TEXT NOT NULL DEFAULT 'blue', -- black | blue | green | magenta | orange | violet | white
    published INTEGER NOT NULL DEFAULT 0,
    everyone_access INTEGER NOT NULL DEFAULT 0,
    cover_blob_id TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_books_published ON books(published, updated_at DESC);

CREATE TABLE IF NOT EXISTS accesses (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    level TEXT NOT NULL DEFAULT 'reader', -- reader | editor
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (user_id, book_id)
);

CREATE INDEX IF NOT EXISTS idx_accesses_book_user ON accesses(book_id, user_id);

CREATE TABLE IF NOT EXISTS leaves (
    id TEXT PRIMARY KEY NOT NULL,
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    kind TEXT NOT NULL, -- page | section | picture
    title TEXT NOT NULL,
    slug TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    caption TEXT NOT NULL DEFAULT '',
    blob_id TEXT,
    section_theme TEXT,
    position_score REAL NOT NULL DEFAULT 1.0,
    status TEXT NOT NULL DEFAULT 'active', -- active | trashed
    fingerprint TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_leaves_book_status_pos ON leaves(book_id, status, position_score ASC, id ASC);
CREATE INDEX IF NOT EXISTS idx_leaves_blob_id ON leaves(blob_id);

CREATE TABLE IF NOT EXISTS edits (
    id TEXT PRIMARY KEY NOT NULL,
    leaf_id TEXT NOT NULL REFERENCES leaves(id) ON DELETE CASCADE,
    user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    action TEXT NOT NULL, -- create | update | trash
    title_snapshot TEXT NOT NULL,
    body_snapshot TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_edits_leaf_created ON edits(leaf_id, created_at DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS leaf_search_index USING fts5(
    leaf_id UNINDEXED,
    book_id UNINDEXED,
    title,
    content,
    tokenize='porter'
);
