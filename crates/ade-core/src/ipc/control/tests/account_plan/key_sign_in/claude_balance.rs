//! Claude Code's documented billing failure, scoped to an adehq-linked key.

use super::*;

// The hook category is public. The pinned client probe still needs to establish which hook
// and transcript fields the exhausted-credit response produces.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_billing_failure_waits_only_for_a_linked_key_account() {
    for linked in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        drop(core.owner().await);
        let features = [FEATURES, &["key_balance_wait"]].concat();
        let mut owner = core.hello(core.owner_pid, None, &features).await.0;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut session = Session::start(&core, &mut owner, &pair, linked).await;
        session.fails(&core, "billing_error").await;
        let tab = session.tab(&mut owner).await;
        assert!(tab["key_sign_in_refusal"].is_null());
        if linked {
            assert_eq!(tab["waits"]["reason"], "key_balance");
            assert_eq!(tab["key_balance_refusal"]["account_id"], pair.first.id);
        } else {
            assert_ne!(tab["waits"]["reason"], "key_balance");
            assert!(tab["key_balance_refusal"].is_null());
        }
    }
}
