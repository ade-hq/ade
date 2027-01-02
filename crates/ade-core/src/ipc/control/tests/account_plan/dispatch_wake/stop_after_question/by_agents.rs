//! An agent sends another one on, on the account where a third one has stopped at the limit. Its word
//! is no yes to paid work: at a stop that no answer has ended nothing starts, and the old agent stays.
use super::*;

/// The lead of the project asks for it.
pub(super) async fn the_lead_sends_on(core: &Core, team: &Team, worker: &Value) -> Value {
    under_lock(core, || {
        let started_by = json!({"kind":"role", "role_id":team.lead["role"]["id"]});
        core.db()
            .execute(
                "UPDATE roles SET started_by = ?2 WHERE id = ?1",
                params![
                    worker["role"]["id"].as_str().unwrap(),
                    started_by.to_string()
                ],
            )
            .unwrap();
    });
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    let mut args = stop(worker);
    args["session"] = json!("resume");
    lead.mutation("agent.relaunch", args, Uuid::now_v7()).await
}

pub(super) fn still_runs(core: &Core, worker: &Value, answer: &Value) {
    let terminal = &worker["terminal"];
    let generation = terminal["generation"].as_u64().unwrap();
    assert!(
        terminal_generation(core, terminal, generation).is_some(),
        "the old agent is gone: {answer}"
    );
}

/// The limit no longer stands in the way. The project's approval of paid work is another matter.
fn goes_on(answer: &Value) {
    assert!(
        answer["ok"] == true || answer["error"]["code"] == "approval_required",
        "the limit still holds it: {answer}"
    );
}

/// Codex was asked before the stop and showed room, and gives no answer now.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_sends_nobody_on_after_a_stop_until_codex_shows_room() {
    let (scene, idle) = Scene::beside_an_idle_agent(Failure::NoNetwork).await;
    scene.program.fail(&scene.account);
    let begun = starts(&scene.core, 0).len();
    let answer = the_lead_sends_on(&scene.core, &scene.team, &idle).await;
    println!("ADE1108 an agent sends another one on after a stop: {answer}");
    assert_eq!(answer["ok"], false, "started on the old room: {answer}");
    let details = &answer["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{answer}");
    assert_eq!(details["account_id"], scene.account.id, "{answer}");
    began_nothing(&scene.core, begun, &answer);
    still_runs(&scene.core, &idle, &answer);
}

/// The same question brings room, so the agent goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_sends_another_one_on_once_codex_shows_room_after_the_stop() {
    let (scene, idle) = Scene::beside_an_idle_agent(Failure::NoNetwork).await;
    scene.says(20);
    let asked = scene.program.questions();
    let answer = the_lead_sends_on(&scene.core, &scene.team, &idle).await;
    println!("ADE1108 an agent sends another one on, room after the stop: {answer}");
    goes_on(&answer);
    assert_eq!(scene.program.questions() - asked, 1, "{answer}");
}

/// Nobody can ask such an account, as every Claude Code account on Windows.
pub(super) async fn claude_with_an_idle_agent(
    overage: &str,
) -> (Core, Team, Account, Value, Value, Client) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    core.service().pty.test_queue_turn_gates();
    let mut team = Team::start(&core).await;
    let (account, stopped, first, mut stopped_peer) = claude_ready_to_stop(&core, &mut team).await;
    let (idle_one, launch) = core
        .launch(
            &mut team.owner,
            &team.project,
            &account.id,
            "idle",
            "worker",
        )
        .await;
    let mut peer = verified_claude(&core, &idle_one["terminal"], &launch, false).await;
    idle(&core, &mut peer, &idle_one["terminal"], &launch).await;
    claude_stops(&core, &mut stopped_peer, &stopped["terminal"], &first).await;
    let terms = json!({"account_id":account.id, "overage":overage});
    ok(&team.owner.req("account.update", terms).await);
    (core, team, account, stopped, idle_one, peer)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_sends_nobody_on_after_a_stop_on_a_claude_that_nobody_can_ask() {
    let (core, team, account, _, worker, _peer) = claude_with_an_idle_agent("unknown").await;
    let begun = starts(&core, 0).len();
    let answer = the_lead_sends_on(&core, &team, &worker).await;
    println!("ADE1108 an agent sends Claude Code on after a stop, charges unknown: {answer}");
    let details = &answer["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{answer}");
    assert_eq!(details["account_id"], account.id, "{answer}");
    began_nothing(&core, begun, &answer);
    still_runs(&core, &worker, &answer);
}

/// The person has allowed paid work after the limit on that account in this project.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consent_to_paid_work_lets_an_agents_start_past_a_stop_on_claude() {
    let (core, mut team, account, _, worker, _peer) = claude_with_an_idle_agent("unknown").await;
    let consent = json!({"project_id":team.project, "account_id":account.id, "allowed":true});
    ok(&team.owner.req("control.overage.set", consent).await);
    let begun = starts(&core, 0).len();
    let answer = the_lead_sends_on(&core, &team, &worker).await;
    println!("ADE1108 an agent sends Claude Code on after a stop, paid work allowed: {answer}");
    began_once(&core, begun, &answer);
}

/// Work past the plan costs nothing there. Only a reset that the stop names holds an agent, and no
/// longer than until then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_extra_charges_only_a_named_reset_holds_an_agents_start_on_claude() {
    for named in [true, false] {
        let (core, team, account, stopped, worker, _peer) = claude_with_an_idle_agent("none").await;
        let reset = now() + HOUR;
        if named {
            let limit = json!({"kind":"usage_limit", "resets_at":timestamp(reset),
                "source":"forwarder"});
            under_lock(&core, || {
                let changed = core.db().execute(
                    "UPDATE generations
                     SET launch = json_set(launch, '$.adapter.binding.limit', json(?2))
                     WHERE terminal_id = ?1",
                    params![
                        stopped["terminal"]["id"].as_str().unwrap(),
                        limit.to_string()
                    ],
                );
                assert_eq!(changed.unwrap(), 1);
            });
        }
        let begun = starts(&core, 0).len();
        let answer = the_lead_sends_on(&core, &team, &worker).await;
        println!("ADE1108 no extra charges, a named reset {named}: {answer}");
        if !named {
            goes_on(&answer);
            continue;
        }
        let details = &answer["error"]["details"];
        assert_eq!(details["reason"], "vendor_limit_reached", "{answer}");
        assert_eq!(details["account_id"], account.id, "{answer}");
        assert_eq!(details["resets_at"], timestamp(reset), "{answer}");
        began_nothing(&core, begun, &answer);
        still_runs(&core, &worker, &answer);
    }
}
