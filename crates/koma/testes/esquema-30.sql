CREATE TABLE schema_migrations (
      version INTEGER PRIMARY KEY,
      name TEXT NOT NULL,
      applied_at TEXT NOT NULL
    );
CREATE TABLE users (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      name TEXT NOT NULL,
      email TEXT NOT NULL UNIQUE,
      password_hash TEXT NOT NULL,
      role INTEGER NOT NULL DEFAULT 4,
      limite INTEGER NOT NULL DEFAULT 100000,
      gerado INTEGER NOT NULL DEFAULT 0,
      limit_page_upload INTEGER NOT NULL DEFAULT 200,
      foto TEXT,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL
    );
CREATE TABLE sessions (
      token TEXT PRIMARY KEY,
      user_id INTEGER NOT NULL,
      expires_at TEXT NOT NULL,
      created_at TEXT NOT NULL,
      FOREIGN KEY(user_id) REFERENCES users(id) ON DELETE CASCADE
    );
CREATE TABLE sections (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      user_id INTEGER NOT NULL,
      name TEXT NOT NULL,
      priority INTEGER NOT NULL DEFAULT 10,
      status TEXT NOT NULL DEFAULT 'completed',
      internal_status TEXT NOT NULL DEFAULT 'idle',
      source_lang TEXT NOT NULL DEFAULT 'auto',
      target_lang TEXT NOT NULL DEFAULT 'pt-BR',
      provider_lang TEXT NOT NULL DEFAULT 'google',
      include_logs INTEGER NOT NULL DEFAULT 0,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      FOREIGN KEY(user_id) REFERENCES users(id) ON DELETE CASCADE
    );
CREATE TABLE section_images (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      section_id INTEGER NOT NULL,
      order_index INTEGER NOT NULL,
      original_name TEXT NOT NULL,
      mime TEXT NOT NULL,
      size_bytes INTEGER NOT NULL,
      original_path TEXT NOT NULL,
      translated_path TEXT,
      status TEXT NOT NULL DEFAULT 'completed',
      translation_status TEXT NOT NULL DEFAULT 'translated',
      selected_for_processing INTEGER NOT NULL DEFAULT 1,
      source_lang TEXT,
      target_lang TEXT,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      FOREIGN KEY(section_id) REFERENCES sections(id) ON DELETE CASCADE
    );
CREATE TABLE kv_store (
      key TEXT PRIMARY KEY,
      value TEXT NOT NULL,
      expires_at INTEGER
    );
CREATE TABLE section_image_ocr_items (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      section_image_id INTEGER NOT NULL,
      det_id INTEGER NOT NULL,
      cls_name TEXT,
      conf REAL,
      x1 INTEGER NOT NULL,
      y1 INTEGER NOT NULL,
      x2 INTEGER NOT NULL,
      y2 INTEGER NOT NULL,
      ocr_text TEXT NOT NULL DEFAULT '',
      translated_text TEXT NOT NULL DEFAULT '',
      created_at TEXT NOT NULL,
      FOREIGN KEY(section_image_id) REFERENCES section_images(id) ON DELETE CASCADE
    );
CREATE INDEX idx_section_image_ocr_items_image
      ON section_image_ocr_items(section_image_id);
CREATE TABLE translation_reports (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      user_id INTEGER NOT NULL,
      reason TEXT NOT NULL,
      page_url TEXT NOT NULL,
      image_url TEXT NOT NULL,
      item_id TEXT NOT NULL DEFAULT '',
      box_json TEXT NOT NULL,
      ocr_text TEXT NOT NULL DEFAULT '',
      translated_text TEXT NOT NULL DEFAULT '',
      metadata_json TEXT NOT NULL DEFAULT '{}',
      status TEXT NOT NULL DEFAULT 'open',
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL, image_crop TEXT NOT NULL DEFAULT '', corrected_text TEXT NOT NULL DEFAULT '',
      FOREIGN KEY(user_id) REFERENCES users(id) ON DELETE CASCADE
    );
CREATE INDEX idx_translation_reports_user
      ON translation_reports(user_id);
CREATE INDEX idx_translation_reports_reason
      ON translation_reports(reason);
CREATE INDEX idx_translation_reports_status
      ON translation_reports(status);
CREATE INDEX idx_translation_reports_created_at
      ON translation_reports(created_at);
CREATE TABLE works (
      id INTEGER PRIMARY KEY AUTOINCREMENT, user_id INTEGER NOT NULL REFERENCES users(id),
      source TEXT NOT NULL, source_id TEXT NOT NULL, title TEXT NOT NULL, metadata_json TEXT NOT NULL,
      favorite INTEGER NOT NULL DEFAULT 0, paused INTEGER NOT NULL DEFAULT 0,
      sync_requested INTEGER NOT NULL DEFAULT 1, stage TEXT NOT NULL DEFAULT 'discovering',
      sync_attempts INTEGER NOT NULL DEFAULT 0, sync_retry_after INTEGER NOT NULL DEFAULT 0,
      message TEXT NOT NULL DEFAULT '', last_synced_at TEXT, last_opened_at TEXT,
      created_at TEXT NOT NULL, updated_at TEXT NOT NULL, last_processed_at INTEGER NOT NULL DEFAULT 0, target_language TEXT NOT NULL DEFAULT 'pt-br', chapter_choice TEXT, start_number REAL, UNIQUE(user_id, source, source_id)
    );
CREATE TABLE work_chapters (
      id INTEGER PRIMARY KEY AUTOINCREMENT, work_id INTEGER NOT NULL REFERENCES works(id),
      chapter_key TEXT NOT NULL, source_id TEXT NOT NULL, title TEXT NOT NULL, number TEXT,
      volume TEXT, language TEXT NOT NULL, position REAL NOT NULL, page_count INTEGER NOT NULL,
      section_id INTEGER REFERENCES sections(id), state TEXT NOT NULL DEFAULT 'queued',
      message TEXT NOT NULL DEFAULT '', attempts INTEGER NOT NULL DEFAULT 0,
      retry_after INTEGER NOT NULL DEFAULT 0, read_done INTEGER NOT NULL DEFAULT 0,
      created_at TEXT NOT NULL, updated_at TEXT NOT NULL, version_attempts INTEGER NOT NULL DEFAULT 0, phantom INTEGER NOT NULL DEFAULT 0, UNIQUE(work_id, chapter_key)
    );
CREATE TABLE work_pages (
      id INTEGER PRIMARY KEY AUTOINCREMENT, chapter_id INTEGER NOT NULL REFERENCES work_chapters(id),
      page_index INTEGER NOT NULL, source_file TEXT NOT NULL, image_id INTEGER REFERENCES section_images(id),
      state TEXT NOT NULL DEFAULT 'download', ocr_json TEXT, width INTEGER, height INTEGER,
      message TEXT NOT NULL DEFAULT '', recovery_attempted INTEGER NOT NULL DEFAULT 0, upgrade_pending INTEGER NOT NULL DEFAULT 0, render_stale INTEGER NOT NULL DEFAULT 0, UNIQUE(chapter_id, page_index)
    );
CREATE TABLE catalog_cache (source_id TEXT PRIMARY KEY, metadata_json TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE TABLE automation_lock (id INTEGER PRIMARY KEY CHECK(id=1), owner TEXT NOT NULL, pid INTEGER NOT NULL, process_started TEXT NOT NULL);
CREATE INDEX idx_work_chapters_pending ON work_chapters(work_id, state, position);
CREATE INDEX idx_work_pages_chapter ON work_pages(chapter_id, page_index);
CREATE INDEX idx_work_pages_resumo ON work_pages(chapter_id, state, image_id, upgrade_pending, render_stale);
CREATE INDEX idx_work_pages_imagem ON work_pages(image_id);
CREATE INDEX idx_work_pages_redesenhar ON work_pages(id) WHERE render_stale=1;
CREATE INDEX idx_section_images_sem_traducao ON section_images(id) WHERE translated_path IS NULL;
CREATE TABLE work_source_versions (
      work_id INTEGER NOT NULL REFERENCES works(id), chapter_key TEXT NOT NULL,
      source_id TEXT NOT NULL, metadata_json TEXT NOT NULL, PRIMARY KEY(work_id, chapter_key, source_id)
    );
CREATE TABLE work_chapter_attempts (
      id INTEGER PRIMARY KEY AUTOINCREMENT, chapter_id INTEGER NOT NULL REFERENCES work_chapters(id),
      source_id TEXT NOT NULL, section_id INTEGER REFERENCES sections(id), pages_json TEXT NOT NULL,
      created_at TEXT NOT NULL
    );
CREATE TABLE work_source_checks (
      work_id INTEGER NOT NULL REFERENCES works(id), kind TEXT NOT NULL,
      url TEXT NOT NULL, status TEXT NOT NULL, message TEXT NOT NULL, checked_at TEXT NOT NULL,
      PRIMARY KEY(work_id,kind,url)
    );
CREATE TABLE work_catalog_sources (
      work_id INTEGER NOT NULL REFERENCES works(id), provider TEXT NOT NULL,
      url TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending',
      chapter_count INTEGER NOT NULL DEFAULT 0, message TEXT NOT NULL DEFAULT '', checked_at TEXT,
      PRIMARY KEY(work_id,provider,url)
    );
CREATE TABLE translation_cooldown (
      id INTEGER PRIMARY KEY CHECK(id=1), retry_after INTEGER NOT NULL,
      code TEXT NOT NULL, message TEXT NOT NULL
    );
CREATE TABLE translation_checkpoints (
      cache_key TEXT PRIMARY KEY, result_json TEXT NOT NULL
    );
CREATE TABLE work_chapter_cloud (
      chapter_id INTEGER PRIMARY KEY,
      remote_path TEXT NOT NULL,
      signature TEXT NOT NULL,
      size_bytes INTEGER NOT NULL,
      local_bytes INTEGER NOT NULL DEFAULT 0,
      uploaded_at TEXT NOT NULL,
      evicted INTEGER NOT NULL DEFAULT 0
    , restored_at TEXT);
CREATE INDEX idx_section_images_section ON section_images(section_id, order_index);
