-- A completed lease still protects replay of the final bootstrap page until
-- its original expiry. It no longer consumes the per-user active scan limit.
ALTER TABLE sync_bootstrap_leases ADD COLUMN completed_at INTEGER
    CHECK (completed_at IS NULL OR completed_at >= 0);
