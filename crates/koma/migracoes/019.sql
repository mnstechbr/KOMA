INSERT OR IGNORE INTO kv_store (key, value, expires_at)
    SELECT 'koma:sources:v1', '{"unofficial":true}', NULL WHERE EXISTS (SELECT 1 FROM works);