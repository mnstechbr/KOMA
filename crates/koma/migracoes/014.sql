
    UPDATE section_images SET translated_path=NULL WHERE translated_path IS NOT NULL;
    UPDATE work_pages SET upgrade_pending=1 WHERE state='review' AND image_id IS NOT NULL;
  