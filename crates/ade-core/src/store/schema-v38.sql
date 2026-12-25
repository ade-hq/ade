ALTER TABLE roles ADD COLUMN local TEXT CHECK (local IS NULL OR json_valid(local));
