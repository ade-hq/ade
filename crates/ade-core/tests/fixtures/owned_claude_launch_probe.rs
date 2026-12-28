//! Probe-only same-process mail redelivery through the real managed Claude launch.

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::{keeps_dialogue_package, processes, real_client::Core};

fn observed(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join("counts.json")).unwrap()).unwrap()
}

fn record(dir: &Path, name: &str, value: Value) {
    let temporary = dir.join(format!("{name}.next"));
    fs::write(&temporary, value.to_string()).unwrap();
    fs::rename(temporary, dir.join(name)).unwrap();
}

fn wait(label: &str, duration: Duration, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < duration, "waiting for {label}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn send(core: &mut Core, project: &Value, role: &Value, text: &str) -> Value {
    core.write(
        "mail.send",
        json!({"project_id":project, "to":{"kind":"role","role_id":role}, "text":text}),
    )["message"]["id"]
        .clone()
}

fn messages(core: &mut Core, project: &Value, role: &Value) -> Vec<Value> {
    core.read(
        "mail.list",
        json!({"project_id":project,"holder":{"kind":"role","role_id":role}}),
    )["messages"]
        .as_array()
        .unwrap()
        .clone()
}

fn delivery(core: &mut Core, project: &Value, role: &Value, id: &Value) -> Value {
    messages(core, project, role)
        .into_iter()
        .find(|message| message["id"] == *id)
        .unwrap()["delivery"]
        .clone()
}

fn slot(db: &rusqlite::Connection, account: &str) -> String {
    db.query_row(
        "SELECT json_extract(key_binding, '$.slot') FROM accounts WHERE id = ?1",
        [account],
        |row| row.get(0),
    )
    .unwrap()
}

fn client_pid(home: &Path) -> u32 {
    let clients = processes(
        "--input-format\0stream-json",
        &format!("CLAUDE_CONFIG_DIR={}\0", home.display()),
    );
    let [pid] = clients.as_slice() else {
        panic!(
            "expected one running managed client, found {}",
            clients.len()
        );
    };
    *pid
}

#[test]
#[ignore = "hosted ADE-924 loopback wake carrier with a synthetic credential only"]
fn linked_key_mail_wakes_in_the_same_managed_dialogue() {
    let binary = PathBuf::from(std::env::var_os("ADE_CLAUDE").unwrap());
    let admission = PathBuf::from(std::env::var_os("ADE_924_PROBE_ADMISSION").unwrap());
    let dir = PathBuf::from(std::env::var_os("ADE_924_PROBE_DIRECTORY").unwrap());
    let seed = std::env::var("ADE_924_PROBE_SEED").unwrap();
    let control = std::env::var("ADE_924_PROBE_MODE").unwrap() == "control";
    assert!(!admission.exists());

    println!("ADE924 stage=enrollment");
    let mut core = Core::start("claude", &binary);
    keeps_dialogue_package(&core);
    let added = core.fixture_reply(
        "account.key_add",
        json!({"client":"claude_code","label":"ADE fixture launch",
               "key":format!("sk-ant-api03-probe-{seed}")}),
    );
    assert_eq!(added["ok"], true, "synthetic enrollment refused");
    let account = &added["result"]["account"];
    let account_id = account["id"].as_str().unwrap();
    let db = core.fixture_database();
    let first_slot = slot(&db, account_id);
    let home = PathBuf::from(account["home"]["path"].as_str().unwrap());
    fs::write(
        home.join(".claude.json"),
        r#"{"hasCompletedOnboarding":true,"theme":"dark"}"#,
    )
    .unwrap();
    fs::write(
        home.join("settings.json"),
        json!({"permissions":{"allow":["Bash(ade --json mail inbox)","Bash(ade --json mail ack *)"]}}).to_string(),
    ).unwrap();
    let project = core.project("stand-in");
    core.read(
        "project.set_agent_mode",
        json!({"project_id":project,"mode":"team"}),
    );
    core.read(
        "account.project.set",
        json!({
            "project_id":project, "allowed":[{"account_id":account_id,"spend_cap":null}],
            "auto_move":true
        }),
    );

    println!("ADE924 stage=unadmitted");
    let args = json!({
        "project_id":project, "role":{"key":"probe","title":"Probe"},
        "client":"claude_code", "managed":true, "account_id":account_id,
        "cwd":{"kind":"project"}, "control":{"set":"worker"}, "prompt":"Reply to this fixture."
    });
    let refused = core.fixture_reply("agent.start", args.clone());
    assert_eq!(refused["error"]["details"]["reason"], "key_spending_off");
    assert_eq!(observed(&dir)["a"], 0);
    assert_eq!(observed(&dir)["b"], 0);
    fs::write(admission, account_id).unwrap();

    println!("ADE924 stage=first-turn");
    let started = core.fixture_reply("agent.start", args);
    assert_eq!(
        started["ok"], true,
        "the isolated managed start was refused"
    );
    let terminal = &started["result"]["terminal"]["id"];
    let role = &started["result"]["role"]["id"];
    let generation = &started["result"]["terminal"]["generation"];
    let short = Duration::from_secs(30);
    wait("first managed turn through the original key", short, || {
        observed(&dir)["old"].as_u64().unwrap() > 0
            && core.tab(terminal)["agent"]["state"] == "waiting_input"
    });
    let pid = client_pid(&home);
    fs::write(dir.join("arm"), "").unwrap();
    let first = send(&mut core, &project, role, "Read the first fixture letter");
    record(&dir, "first.json", json!([first]));

    println!("ADE924 stage=delivered-before-refusal");
    wait("the actual inbox tool read the first letter", short, || {
        observed(&dir)["before"] == json!([1])
            && delivery(&mut core, &project, role, &first)["state"] == "delivered"
    });
    println!("ADE924 stage=typed-refusal");
    wait("typed linked-key refusal", Duration::from_secs(540), || {
        core.tab(terminal)["key_sign_in_refusal"]["account_id"] == account_id
    });
    assert_eq!(client_pid(&home), pid);
    assert_eq!(core.tab(terminal)["generation"], *generation);
    assert_eq!(
        delivery(&mut core, &project, role, &first)["state"],
        "delivered"
    );

    // Make this claim old enough for the product's ordinary lease sweep. The sweep owns the
    // release, publication and any delivery transition. This fixture changes only the time.
    assert_eq!(
        db.execute(
            "UPDATE messages SET delivered_at = 0 WHERE id = ?1 AND state = 'delivered'",
            [first.as_str().unwrap()]
        )
        .unwrap(),
        1
    );
    wait("the original lease returned the letter", short, || {
        delivery(&mut core, &project, role, &first)["state"] == "queued"
    });

    println!("ADE924 stage=more-work-held");
    let second = send(&mut core, &project, role, "Read the second fixture letter");
    assert_eq!(
        delivery(&mut core, &project, role, &second)["kept"],
        "key_sign_in"
    );
    let task = core.write(
        "task.create",
        json!({
            "project_id":project, "title":"Fixture task", "kind":"routine"
        }),
    )["task"]["id"]
        .clone();
    let assignment = core.write(
        "task.dispatch",
        json!({
            "task_id":task, "to":{"kind":"role","role_id":role}, "purpose":"work",
            "note":"Check the fixture"
        }),
    );
    assert_eq!(assignment["unread_dispatch"]["kept"], "key_sign_in");
    let task_mail = messages(&mut core, &project, role)
        .into_iter()
        .find(|message| message["task_id"] == task)
        .unwrap()["id"]
        .clone();
    let ids = [first, second, task_mail];
    assert!(
        ids.iter()
            .all(|id| delivery(&mut core, &project, role, id)["state"] == "queued")
    );
    record(&dir, "held.json", json!(ids));

    println!("ADE924 stage=replacement");
    fs::write(dir.join("replacement"), "").unwrap();
    let replaced = core.fixture_reply(
        "account.key_replace",
        json!({"account_id":account_id,"key":format!("sk-ant-api03-probe-{seed}-next")}),
    );
    assert_eq!(replaced["ok"], true, "synthetic replacement was refused");
    assert_ne!(slot(&db, account_id), first_slot);

    if control {
        println!("ADE924 stage=control-held");
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) {
            assert_eq!(
                core.tab(terminal)["key_sign_in_refusal"]["account_id"],
                account_id
            );
            assert_eq!(observed(&dir)["wakeRequests"], 0);
            assert!(
                ids.iter()
                    .all(|id| delivery(&mut core, &project, role, id)["state"] == "queued")
            );
            thread::sleep(Duration::from_millis(250));
        }
    } else {
        println!("ADE924 stage=wake-without-input");
        assert_eq!(core.tab(terminal)["key_sign_in_refusal"], Value::Null);
        wait(
            "the real client receives all held mail after replacement without input",
            Duration::from_secs(90),
            || observed(&dir)["phase"] == "complete",
        );
        let seen = observed(&dir);
        assert_eq!(seen["after"], json!([1, 1, 1]));
        assert_eq!(seen["empty"], true);
        assert_eq!(seen["staleAfter"], 0);
        assert!(seen["next"].as_u64().unwrap() > 0);
        assert!(
            ids.iter()
                .all(|id| delivery(&mut core, &project, role, id)["state"] == "acked")
        );
    }

    println!("ADE924 stage=verified");
    assert_eq!(core.tab(terminal)["generation"], *generation);
    assert_eq!(client_pid(&home), pid);
    assert_eq!(observed(&dir)["b"], 0);
}
