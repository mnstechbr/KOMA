
    UPDATE work_pages SET ocr_json=NULL, state='ocr', recovery_attempted=0, message=''
      WHERE state='translation' AND image_id IS NOT NULL;
  