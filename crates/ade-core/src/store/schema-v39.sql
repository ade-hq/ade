ALTER TABLE recovery_episodes ADD COLUMN next_reset TEXT CHECK (next_reset IS NULL OR json_valid(next_reset));
