-- All accounts in schema 14 use revision 1 of the adapter for their client.
ALTER TABLE accounts ADD COLUMN adapter_version INTEGER NOT NULL DEFAULT 1 CHECK (adapter_version > 0);

-- The same identity is part of a role's recorded launch. Shell generations have no launch.
UPDATE generations SET launch = json_set(launch, '$.adapter_version', 1)
WHERE CASE WHEN json_valid(launch) THEN json_type(launch, '$.client') = 'text' ELSE 0 END;
