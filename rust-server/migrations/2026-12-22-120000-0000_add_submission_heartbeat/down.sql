DROP INDEX IF EXISTS challenge_submissions_pending_idx;

ALTER TABLE challenge_submissions DROP COLUMN IF EXISTS heartbeat_at;
