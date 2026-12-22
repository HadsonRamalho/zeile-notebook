ALTER TABLE challenge_submissions
    ADD COLUMN IF NOT EXISTS heartbeat_at TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS challenge_submissions_pending_idx
    ON challenge_submissions (created_at)
    WHERE status IN ('queued', 'running');
