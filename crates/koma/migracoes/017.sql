
    CREATE TABLE IF NOT EXISTS work_chapter_cloud (
      chapter_id INTEGER PRIMARY KEY,
      remote_path TEXT NOT NULL,
      signature TEXT NOT NULL,
      size_bytes INTEGER NOT NULL,
      local_bytes INTEGER NOT NULL DEFAULT 0,
      uploaded_at TEXT NOT NULL,
      evicted INTEGER NOT NULL DEFAULT 0
    );
  