
    UPDATE works SET sync_requested=1, sync_attempts=0, sync_retry_after=0;
    UPDATE work_chapters SET state='queued', attempts=0, version_attempts=0, retry_after=0, message=''
      WHERE state='error';
  