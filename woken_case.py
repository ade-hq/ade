# Puts the case of a try woken before the announced reset where this commit has none.
import os
root="crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/own_stops/announced_reset"
here=root+"/signed_outside.rs"
if os.path.exists(here): p,a=here,"/// Event: an agent comes to the bound of its account, and the other one has been signed in with a\n"
else: p,a=root+".rs","/// The same setting with the plan's own sign-in: it is asked once and started.\n"
s=open(p,encoding="utf-8").read(); assert s.count(a)==1
open(p,"w",encoding="utf-8",newline="\n").write(s.replace(a,"""/// Event: the three tries on the second account have failed, and something wakes the recovery before
/// the announced reset of the first one. The second account has room, and its stored sign-in still
/// names the plan, but its client says that a key pays, or gives no answer. That try rests on no
/// time, and it starts nothing either. By the plan that the client names it is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_woken_before_the_announced_reset_starts_no_key_that_only_the_client_knows() {
    let mut all = Vec::new();
    let mut expected = Vec::new();
    for &way in unasked_ways() {
        for method in ["api_key", "silent", "claude.ai"] {
            let (core, pair, _worker, reset, _) = tries_spent_on_the_second_account().await;
            never_asked_by(&core, &pair.second, way);
            works_after_the_failed_tries(&core).await;
            client_says(&pair.second, method);
            under_lock(&core, || looks_again(&core));
            let mut started = wait("the question of this try, or its start", || {
                if let Ok(launch) = core.launches.try_recv() {
                    return Some(Some(launch));
                }
                (questions(&pair.second) > 0).then_some(None)
            })
            .await;
            if started.is_none() {
                two_looks(&core).await;
                tokio::time::sleep(Duration::from_secs(2)).await;
                started = core.launches.try_recv().ok();
            }
            assert!(now() < reset, "the reset has not come");
            let asked = questions(&pair.second);
            let home = (started.as_ref())
                .and_then(|launch| launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")));
            eprintln!("ran: a try woken early, {way:?}, {method}: a start on {home:?}, asked {asked}");
            all.push((format!("{way:?} {method}"), usize::from(started.is_some())));
            expected.push((format!("{way:?} {method}"), usize::from(method == "claude.ai")));
        }
    }
    assert_eq!(all, expected);
}

"""+a))
