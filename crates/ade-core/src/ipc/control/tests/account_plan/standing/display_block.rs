use super::*;

const HOUR: i64 = 60 * MINUTE;

async fn watch(owner: &mut Client, ids: &[&str]) {
    let reply = owner
        .req("usage.limits.watch", json!({"account_ids": ids}))
        .await;
    ok(&reply);
}

fn blocked(core: &Core, account: &Account) -> bool {
    store(core)
        .lock()
        .unwrap()
        .claude_usage_probe_blocked(&account.id, "2.1.318")
        .unwrap()
}

fn cache_claude_version(core: &Core, expected: &str) {
    // The display deadline is shorter than the shutdown allowance for a cold version lookup.
    assert_eq!(
        core.service()
            .installed_client_version(AccountClient::ClaudeCode)
            .as_deref(),
        Some(expected)
    );
}

async fn model_call_during_display_read(late: bool) -> (Core, Arc<Vendor>, Pair) {
    let timeout = if late { 1_000 } else { 10_000 };
    let (core, vendor, mut owner, pair) = with_pair(looks_often(&format!(
        "vendor_command_timeout_ms = {timeout}\n"
    )))
    .await;
    if late {
        cache_claude_version(&core, "2.1.318");
    }
    five_hour(&core, &pair.first, (20, now() + HOUR), now() - 6 * MINUTE);
    let asked = vendor.asked_of(&pair.first);
    vendor.silent.store(true, Ordering::SeqCst);
    vendor.model_call.store(true, Ordering::SeqCst);
    watch(&mut owner, &[&pair.first.id]).await;
    wait("the display question reached Claude", || {
        (vendor.asked_of(&pair.first) == asked + 1).then_some(())
    })
    .await;

    if late {
        watch(&mut owner, &[]).await;
        wait("the display caller timed out and lost its entry", || {
            core.service()
                .usage
                .visible
                .forget_closed_account_for_test(&pair.first.id)
                .then_some(())
        })
        .await;
    }

    under_lock(&core, || {
        core.db().execute(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.identity', 'new sign-in') WHERE id = ?1",
            [&pair.first.id],
        ).unwrap();
    });
    let previous = stored(&core, &pair.first);
    vendor.silent.store(false, Ordering::SeqCst);
    wait(
        "the display model call was blocked for the version that ran",
        || blocked(&core, &pair.first).then_some(()),
    )
    .await;
    assert_eq!(
        stored(&core, &pair.first),
        previous,
        "only the probe block was saved"
    );
    assert_eq!(vendor.asked_of(&pair.first), asked + 1);
    (core, vendor, pair)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_display_model_call_blocks_the_probe_after_a_sign_in_change() {
    if has_a_probe() {
        model_call_during_display_read(false).await;
    } else {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_display_model_call_keeps_its_block_after_eviction_and_restart() {
    if !require_probe() {
        return;
    }
    let (mut core, vendor, pair) = model_call_during_display_read(true).await;
    let asked = vendor.asked_of(&pair.first);
    core.restart();
    let mut owner = core.owner().await;
    assert!(
        blocked(&core, &pair.first),
        "the block survived the core restart"
    );

    vendor.model_call.store(false, Ordering::SeqCst);
    vendor.updated.store(true, Ordering::SeqCst);
    fs::write(
        core.root.path().join("bin/claude"),
        "updated Claude executable",
    )
    .unwrap();
    cache_claude_version(&core, "2.1.358");
    vendor.says(30, now() + HOUR);
    watch(&mut owner, &[&pair.first.id]).await;
    wait("the newly installed version is asked for limits", || {
        (vendor.asked_of(&pair.first) == asked + 1).then_some(())
    })
    .await;
}
