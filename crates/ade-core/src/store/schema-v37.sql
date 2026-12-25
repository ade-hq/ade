-- An open engine name from the launch, for responses on that exact local model (usage.md 5.9).
-- NULL means execution location is unknown.
ALTER TABLE usage_buckets ADD COLUMN local_engine TEXT;
