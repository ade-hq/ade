ALTER TABLE accounts ADD COLUMN limit_ceiling_percent INTEGER
    CHECK (limit_ceiling_percent IS NULL OR (limit_ceiling_percent BETWEEN 0 AND 100 AND kind = 'subscription'));

ALTER TABLE project_account_settings ADD COLUMN limit_share_percent INTEGER
    CHECK (limit_share_percent BETWEEN 0 AND 100);

DELETE FROM role_accounts;
