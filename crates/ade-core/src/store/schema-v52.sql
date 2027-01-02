ALTER TABLE accounts ADD COLUMN key_binding TEXT
  CHECK (key_binding IS NULL OR (kind = 'api_key' AND json_valid(key_binding)));
