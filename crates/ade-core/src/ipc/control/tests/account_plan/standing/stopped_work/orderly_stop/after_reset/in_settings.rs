//! What a person hears of a task that stays unread at a limit, where the settings name another payer
//! than the plan (docs/contracts/accounts.md 1.7).
use super::*;
use payer_files::Names;

/// Event: the person brings an agent back that stands at its limit with a task unread. adehq says
/// that it goes on by itself after the reset only where the plan pays for that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_at_a_limit_is_not_said_to_go_on_by_itself_where_the_settings_name_another_payer() {
    let payers = Names::KINDS.map(Some);
    for names in payers.into_iter().chain([Some(Names::Token), None]) {
        let mut team = team().await;
        let (role, _, limit) = at_its_limit(&mut team, "worker").await;
        allow(&mut team.owner, &role, "ade", &["reset"], 0).await;
        team.restarts().await;
        let looked_at = || {
            let waits = "SELECT checked_at FROM recovery_episodes
                         WHERE state = 'waiting' AND wait_reason = 'limit'";
            let db = team.core.db();
            db.query_row(waits, [], |row| row.get::<_, i64>(0)).ok()
        };
        // The look keeps the time of the newest change that it saw, and only a later one wakes
        // the wait. So the room is written as read at that time: adehq does not look again, and
        // does not start the agent before the person does.
        let looked = wait("adehq's look at the limit", looked_at).await;
        five_hour(&team.core, &team.pair.first, (2, far_reset()), looked);
        if let Some(names) = names {
            names.written(&team.core, &team.pair.first);
        }
        // A newer reading wakes the wait in the recovery's own pass. Of two that begin after the
        // writes, the first is over.
        let begun = team.core.service().recovery.passes_begun();
        wait("a whole pass of the recovery after the room", || {
            (team.core.service().recovery.passes_begun() >= begun + 2).then_some(())
        })
        .await;
        assert_eq!(looked_at(), Some(looked), "{names:?}: adehq looked again");
        let later = "SELECT count(*) FROM generations WHERE terminal_id = ?1 AND n > 1";
        let terminal = [role.terminal["id"].as_str()];
        let started = (team.core.db()).query_row(later, terminal, |row| row.get::<_, i64>(0));
        assert_eq!(started.unwrap(), 0, "{names:?}: adehq started the agent");
        let args = json!({"role_id": role.id, "expect_generation": 1, "session": "resume",
            "grace_ms": 0, "account_id": team.pair.first.id});
        let answer = (team.owner)
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await;
        println!("{names:?}: {answer}");
        let by_itself = matches!(names, None | Some(Names::Token));
        assert_eq!(
            ok(&answer)["unread_dispatch_after_reset"],
            json!({"by_itself": by_itself, "at": limit["until"]}),
            "{names:?}"
        );
    }
}
