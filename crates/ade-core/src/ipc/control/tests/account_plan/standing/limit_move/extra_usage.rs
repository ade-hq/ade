use super::super::extra_usage::{extra_usage_for, with_extra_usage};
use super::*;
use crate::ipc::control::tests::account_plan::extra_usage::notices;

async fn tries_to_move(enabled: bool) {
    if !require_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = with_extra_usage().await;
    let target = &pair.second;
    let answer = if enabled { "none" } else { "unknown" };
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":target.id, "overage":answer}),
        )
        .await);
    extra_usage_for(&vendor, &mut owner, target, enabled).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (target, None)],
        &[],
        true,
    );

    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    play(&mut role, "menu_open", in_an_hour()).await;
    if enabled {
        assert_eq!(
            left_out(&core, &role).await,
            (json!(target.id), json!("metered"))
        );
        stays_where_it_is(&core, &role);
        assert_no_launch(&core);
        assert_eq!(notices(&core, target), 1);
    } else {
        let next = last_launch(&core);
        assert_resume(&next, target, &role.launch);
        let _peer = arrives(&core, &role, &next).await;
        assert_eq!(notices(&core, target), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_off_in_the_full_reply_allows_a_move_after_the_limit() {
    tries_to_move(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_on_in_the_full_reply_refuses_a_move_after_the_limit_and_notifies_once() {
    tries_to_move(true).await;
}
