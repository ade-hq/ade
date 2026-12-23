-- A retired registration keeps its row and frees its home for a new account (accounts.md 7).
ALTER TABLE accounts
  ADD COLUMN profile_retired INTEGER NOT NULL DEFAULT 0 CHECK (profile_retired IN (0,1));

DROP INDEX accounts_live_home;
CREATE UNIQUE INDEX accounts_live_home ON accounts(client, home_canonical)
  WHERE removed_at IS NULL AND profile_retired = 0;
