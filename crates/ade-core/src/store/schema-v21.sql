-- Pending candidates are core-only. They never bind or resume a native session.
CREATE TABLE account_import_roles (
  role_id TEXT PRIMARY KEY NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
  client TEXT NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  session_id TEXT NOT NULL UNIQUE,
  language TEXT,
  read_paths TEXT NOT NULL
) STRICT;

CREATE TABLE account_import_receipts (
  preview_id TEXT PRIMARY KEY NOT NULL,
  result TEXT NOT NULL
) STRICT;
