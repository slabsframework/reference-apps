-- Migration: subscriber_invitation_sent_at
-- Design for expand-and-contract rollbacks; after applying run `slabs db dump-schema`.

ALTER TABLE subscribers ADD COLUMN invitation_sent_at TEXT;
