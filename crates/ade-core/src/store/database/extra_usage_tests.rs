use super::*;
use crate::wire::accounts::{AccountClient, AccountOverage, CodexTopUp};

#[test]
fn upgrading_schema_41_keeps_a_codex_subscription_with_a_saved_no_in_its_plan() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let paths = platform.paths.as_ref();
    let db = populated_profile_store(paths, 41);
    db.execute(
        "UPDATE accounts SET overage = 'none', adapter_version = ?1 WHERE id = 'original'",
        [AccountClient::Codex.definition().adapter.version()],
    )
    .unwrap();
    let before = table_rows(&db);
    drop(db);

    let guard = platform.lifetime.acquire_instance().unwrap();
    let store = Store::open(paths, &guard).unwrap();
    assert_table_rows(&store.connection, 54, &before);
    let account = store.account("original").unwrap().unwrap();
    assert_eq!(account.account.overage, AccountOverage::None);
    assert_eq!(account.charges.codex_top_up, Some(CodexTopUp::Off));
    let untouched: (Option<String>, bool, Option<String>) = store
        .connection
        .query_row(
            "SELECT codex_top_up, extra_charge_contradicted, extra_charge_evidence
             FROM accounts WHERE id = 'removed' AND overage = 'possible'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(untouched, (None, false, None));
    assert_eq!(
        store
            .connection
            .query_row(
                "SELECT position FROM project_accounts
             WHERE project_id = 'p' AND account_id = 'original'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        0
    );
    let backups = assert_migration_backups(
        &store,
        &[
            (41, 42),
            (42, 43),
            (43, 44),
            (44, 45),
            (45, 46),
            (46, 47),
            (47, 48),
            (48, 49),
            (49, 50),
            (50, 51),
            (51, 52),
            (52, 53),
            (53, 54),
        ],
    );
    assert_stored_rows(&backups[0], 41, &before);
}
