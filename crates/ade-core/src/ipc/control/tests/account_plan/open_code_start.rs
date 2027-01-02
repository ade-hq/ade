//! What confirms the start of an OpenCode role (control.md 6.4): OpenCode sends no report, and
//! its server's answer that it took the first message is the evidence.
use std::time::Duration;

use super::{
    role_profile::start_args,
    unknown_cost::{MODEL, fake_opencode},
    *,
};

/// Past the 30 s that a launch has for its evidence. The core counts them on the real clock.
const PAST_THE_BOUND: Duration = Duration::from_secs(31);

async fn watched(owner: &mut Client, terminal: &Value, until: &str, wait_ms: u64) -> Value {
    let watch = json!([{"terminal_id":terminal["id"], "generation":terminal["generation"]}]);
    let args = json!({"watch":watch, "until":[until], "wait_ms":wait_ms});
    ok(&owner.req("terminal.wait", args).await).clone()
}

/// Event: the person starts an OpenCode role with a task, and the agent works on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_message_that_opencode_took_confirms_the_start() {
    let client = AccountClient::OpenCode2;
    if !client.definition().launch_available {
        ade_platform::fixture_fs::left_out("ADE-786: OpenCode launch is qualified only on Linux");
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (_, launches) = fake_opencode(&core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let account = Account::register(&core, &mut owner, "opencode", client, false).await;
    let mut args = start_args(&pair, "worker");
    args["client"] = json!(client);
    args["account_id"] = json!(account.id);
    args["model"] = json!(MODEL);
    args["prompt"] = json!("Fix the build");
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    launches.recv_timeout(BOUND).unwrap();

    let confirmed = watched(&mut owner, &started["terminal"], "brief_running", 8_000).await;
    assert_eq!(
        confirmed["met"][0]["condition"], "brief_running",
        "{confirmed}"
    );

    tokio::time::sleep(PAST_THE_BOUND).await;
    let later = watched(&mut owner, &started["terminal"], "launch_settled", 0).await;
    let launch = &later["tabs"][0]["launch"];
    assert_eq!(launch["state"], "brief_running", "{later}");
}
