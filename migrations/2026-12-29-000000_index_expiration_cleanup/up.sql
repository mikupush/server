CREATE INDEX file_uploads_expiration_cleanup_idx
    ON file_uploads (expires_at, id)
    WHERE expires_at IS NOT NULL;
