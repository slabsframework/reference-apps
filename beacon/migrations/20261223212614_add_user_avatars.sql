-- Migration: add_user_avatars
-- A teammate's photo, resized to a 256x256 PNG blob. NULL shows their initials.
ALTER TABLE users ADD COLUMN avatar_blob_id TEXT;
CREATE INDEX idx_users_avatar_blob_id ON users (avatar_blob_id);
