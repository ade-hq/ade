use super::*;
use crate::wire::accounts::{AccountSignIn, SignInState};

fn allow_copies(store: &mut Store) {
    let current = store.project_account_plan("p").unwrap();
    let mut plan = current.adoption_draft();
    plan.auto_move = true;
    store
        .replace_account_plan_with_copy_accounts(
            "p",
            current.revision,
            Some(plan),
            Some(&["original".into()]),
        )
        .unwrap();
}

fn copy_store(check: impl FnOnce(&mut Store, &dyn Paths, &InstanceGuard)) {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let paths = platform.paths.as_ref();
    let db = populated_profile_store(paths, 42);
    db.execute(
        "UPDATE accounts SET client = 'claude_code', adapter_version = 1 WHERE id = 'original'",
        [],
    )
    .unwrap();
    drop(db);
    let guard = platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    assert_eq!(store.status().unwrap().schema_version, Some(51));
    assert!(!store.allows_claude_copy("p", "original").unwrap());
    allow_copies(&mut store);
    assert!(store.allows_claude_copy("p", "original").unwrap());
    check(&mut store, paths, &guard);
}

#[test]
fn silent_and_expired_sign_in_checks_keep_the_copy_approval_across_restart() {
    copy_store(|store, paths, guard| {
        let mut row = store.account("original").unwrap().unwrap();
        for (at, state) in [(7, SignInState::Unknown), (8, SignInState::Expired)] {
            store
                .save_account_sign_in(
                    &mut row,
                    AccountSignIn {
                        state,
                        ..Default::default()
                    },
                    at,
                )
                .unwrap();
            assert!(store.allows_claude_copy("p", "original").unwrap());
        }
        let reopened = Store::open(paths, guard).unwrap();
        assert!(reopened.allows_claude_copy("p", "original").unwrap());
    });
}

#[test]
fn real_sign_out_removes_copy_approval_before_the_same_login_returns() {
    copy_store(|store, _, _| {
        let mut row = store.account("original").unwrap().unwrap();
        for (at, state) in [(7, SignInState::SignedOut), (8, SignInState::SignedIn)] {
            store
                .save_account_sign_in(
                    &mut row,
                    AccountSignIn {
                        state,
                        ..Default::default()
                    },
                    at,
                )
                .unwrap();
            assert!(!store.allows_claude_copy("p", "original").unwrap());
        }
    });
}

#[test]
fn storing_a_different_sign_in_method_removes_copy_approval() {
    copy_store(|store, _, _| {
        let mut row = store.account("original").unwrap().unwrap();
        for (at, method) in [(7, "claude.ai"), (8, "api_key")] {
            store
                .save_account_sign_in(
                    &mut row,
                    AccountSignIn {
                        state: SignInState::SignedIn,
                        method: Some(method.into()),
                        ..Default::default()
                    },
                    at,
                )
                .unwrap();
            assert_eq!(store.allows_claude_copy("p", "original").unwrap(), at == 7);
        }
    });
}

#[test]
fn storing_a_different_home_removes_copy_approval() {
    copy_store(|store, _, _| {
        store.connection.execute(
            "UPDATE accounts SET home_canonical = '/fixture/other-home', home_file_id = '11:2' WHERE id = 'original'",
            [],
        ).unwrap();
        assert!(!store.allows_claude_copy("p", "original").unwrap());
    });
}

#[test]
fn permission_does_not_follow_a_new_subscription_added_to_an_all_accounts_plan() {
    copy_store(|store, _, _| {
        let current = store.project_account_plan("p").unwrap();
        let plan = crate::store::account_plan::AccountPlan {
            accounts: Some(crate::store::account_plan::AccountPlanAccounts::All),
            auto_move: true,
            ..Default::default()
        };
        let saved = store
            .replace_account_plan_with_copy_accounts(
                "p",
                current.revision,
                Some(plan),
                Some(&["original".into()]),
            )
            .unwrap();
        store
            .connection
            .execute(
                INSERT_PROFILE_ACCOUNT,
                params!["new", "/fixture/new-profile", "11:2", false, None::<i64>],
            )
            .unwrap();
        store
            .connection
            .execute(
                "UPDATE accounts SET client = 'claude_code', adapter_version = 1 WHERE id = 'new'",
                [],
            )
            .unwrap();
        assert!(store.allows_claude_copy("p", "original").unwrap());
        assert!(!store.allows_claude_copy("p", "new").unwrap());
        assert!(matches!(
            store.replace_account_plan_with_copy_accounts(
                "p",
                saved.revision,
                None,
                Some(&["original".into()])
            ),
            Err(StoreError::InvalidData("Claude copy account list changed"))
        ));
        store
            .replace_account_plan_with_copy_accounts("p", saved.revision, None, Some(&[]))
            .unwrap();
        assert!(!store.allows_claude_copy("p", "original").unwrap());
    });
}
