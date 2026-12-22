-- M8 T10: attempts for stale executing reclaim.
alter table core.action_request
    add column if not exists attempts int not null default 0;

-- Reclaim (run manually or from a future scheduler):
-- update core.action_request
-- set status = 'approved', claimed_at = null, attempts = attempts + 1, updated_at = now()
-- where status = 'executing' and claimed_at < now() - interval '15 minutes';
