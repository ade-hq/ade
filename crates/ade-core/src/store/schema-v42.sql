ALTER TABLE accounts ADD COLUMN codex_top_up TEXT
    CHECK (codex_top_up IN ('off', 'on', 'dont_know'));
ALTER TABLE accounts ADD COLUMN extra_charge_contradicted INTEGER NOT NULL DEFAULT 0
    CHECK (extra_charge_contradicted IN (0, 1));
ALTER TABLE accounts ADD COLUMN extra_charge_evidence TEXT
    CHECK (extra_charge_evidence IS NULL OR json_valid(extra_charge_evidence));

UPDATE accounts SET codex_top_up = 'off'
    WHERE client = 'codex' AND kind = 'subscription' AND overage = 'none';
