
    ALTER TABLE work_pages ADD COLUMN upgrade_pending INTEGER NOT NULL DEFAULT 0;
    UPDATE work_pages SET upgrade_pending=1
      WHERE state IN ('ready','review') AND ocr_json IS NOT NULL AND image_id IS NOT NULL
      AND chapter_id IN (SELECT id FROM work_chapters WHERE lower(language)<>'pt-br');
  