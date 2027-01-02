//! Whether a tab says that its agent's conversation is held (docs/contracts/adapters.md, I4). The
//! list and a window's snapshot have the generations of every tab at hand, and each tab is judged
//! by its own.
use super::*;

/// An agent at work whose conversation can be resumed.
async fn works(core: &Core, owner: &mut Client, pair: &Pair, key: &str) -> (Value, Client) {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, key, "worker")
        .await;
    let peer = verified_claude(core, &started["terminal"], &launch, false).await;
    (started, peer)
}

/// The agent has stopped, and nothing proves that its processes are gone.
async fn stops_unclearly(core: &Core, owner: &mut Client, started: &Value) {
    ok(&owner
        .mutation("agent.stop", stop(started), Uuid::now_v7())
        .await);
    let id = started["terminal"]["id"].as_str();
    wait("the end of the agent", || {
        let ended = "SELECT count(*) FROM generations g JOIN terminals t ON t.id = g.terminal_id
                     WHERE t.id = ?1 AND t.state = 'exited' AND g.ended_at IS NOT NULL";
        let ended: i64 = core.db().query_row(ended, [id], |row| row.get(0)).unwrap();
        (ended == 1).then_some(())
    })
    .await;
    let unclear =
        "UPDATE generations SET survivors = 'possible', tree = NULL WHERE terminal_id = ?1";
    assert_eq!(core.db().execute(unclear, [id]).unwrap(), 1);
}

/// Event: one agent works. Another one, in a later tab, has ended without a proof that its processes
/// are gone, as after a crash. Only that one's conversation is held, wherever the tab is read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_is_held_by_its_own_end_and_not_by_that_of_a_later_tab() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (working, _peer) = works(&core, &mut owner, &pair, "working").await;
    let (ended, _gone) = works(&core, &mut owner, &pair, "ended").await;
    let id = |started: &Value| started["terminal"]["id"].as_str().unwrap().to_owned();
    assert!(
        id(&working) < id(&ended),
        "the ended agent has the later tab"
    );
    stops_unclearly(&core, &mut owner, &ended).await;

    for (started, held, who) in [
        (&ended, true, "the agent with the unclear end"),
        (&working, false, "the working agent"),
    ] {
        let id = id(started);
        let read = owner.req("terminal.read", json!({"terminal_id": id})).await;
        let list = owner
            .req("terminal.list", json!({"project_id": pair.project}))
            .await;
        let mut window = core.owner().await;
        let snapshot = window
            .req(
                "events.subscribe",
                json!({"topics": ["terminals"], "snapshot": true}),
            )
            .await;
        let of = |tabs: &Value| {
            let mut tabs = tabs.as_array().unwrap().iter();
            tabs.find(|tab| tab["id"] == id).unwrap().clone()
        };
        for (place, tab) in [
            ("alone", ok(&read)["terminal"].clone()),
            ("in the list", of(&ok(&list)["terminals"])),
            (
                "in the snapshot",
                of(&ok(&snapshot)["snapshot"]["terminals"]),
            ),
        ] {
            let agent = &tab["agent"];
            let says = agent["notes"]
                .as_array()
                .unwrap()
                .contains(&json!("lease_held"));
            println!(
                "{who}, {place}: held {says}, resumable {}",
                agent["session"]["resumable"]
            );
            assert_eq!(says, held, "{who} is held, {place}: {agent}");
            assert_eq!(
                agent["session"]["resumable"], !held,
                "{who}, {place}: {agent}"
            );
        }
    }
}
