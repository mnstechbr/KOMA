
    UPDATE work_chapters SET state='queued', attempts=0, retry_after=0, message=''
    WHERE state='error' AND (message LIKE '%imagem de capítulo não permitida%' OR message LIKE '%(HTTP 5%');
  