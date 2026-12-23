-- What a role's launches ask of its client (control.md 4.1 and 9). No row: nothing is asked.
CREATE TABLE role_profiles (
  role_id TEXT PRIMARY KEY REFERENCES roles(id) ON DELETE CASCADE,
  answer_language TEXT CHECK (answer_language IS NULL OR answer_language IN ('ru', 'en')),
  permission TEXT NOT NULL DEFAULT 'default' CHECK (permission IN ('default', 'full'))
) STRICT;
