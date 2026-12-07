
    UPDATE works SET message = (SELECT COUNT(*) FROM work_chapters c WHERE c.work_id = works.id AND c.state = 'partial')
      || ' capítulo(s) têm páginas com texto não reconhecido, que ficaram no original. Todos podem ser lidos.'
    WHERE stage = 'partial'
      AND NOT EXISTS (SELECT 1 FROM work_chapters c WHERE c.work_id = works.id AND c.state = 'error')
      AND NOT EXISTS (SELECT 1 FROM work_chapters c WHERE c.work_id = works.id AND c.state NOT IN ('ready','partial','error'));
  