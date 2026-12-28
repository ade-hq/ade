//! Hosted-only carrier. The product branch still refuses paid launches.
#![cfg(feature = "test-loopback")]

#[allow(dead_code)]
#[path = "fixtures/real_client.rs"]
mod real_client;

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use real_client::{Core, PROJECTS};
use serde_json::{Value, json};

fn wait(label: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(55);
    while !ready() {
        assert!(Instant::now() < deadline, "fixture stalled at {label}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn read(path: &Path) -> Value {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn checked(core: &mut Core, op: &str, args: Value) -> Value {
    let write = matches!(op, "account.key_add" | "agent.start");
    let reply = core.spending_probe_reply(op, args, write);
    let code = match reply["error"]["code"].as_str() {
        Some(code)
            if code
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_') =>
        {
            code
        }
        _ => "unknown",
    };
    assert!(reply["ok"] == true, "{op}: {code}");
    reply["result"].clone()
}

#[test]
#[ignore = "hosted runner with the pinned client, disposable key store and loopback"]
fn real_claude_spending_bounds() {
    let variable_path = |name| PathBuf::from(std::env::var_os(name).unwrap());
    let binary = variable_path("ADE_CLAUDE");
    let dir = variable_path("ADE_1111_PROBE_DIR");
    let admission = variable_path("ADE_1111_PROBE_ADMISSION");
    let settings = variable_path("ADE_1111_PROBE_SETTINGS");
    let arm = std::env::var("ADE_1111_PROBE_ARM").unwrap();
    let seed = std::env::var("ADE_1111_PROBE_SEED").unwrap();
    let progress = dir.join("progress.json");
    assert!(!admission.exists());

    println!("ADE1111 stage=core");
    let mut core = Core::start_spending_probe(&binary);
    println!("ADE1111 stage=enrollment");
    let added = checked(
        &mut core,
        "account.key_add",
        json!({"client":"claude_code","label":"Spending bounds fixture",
            "key":format!("sk-ant-api03-probe-{seed}")}),
    );
    let account = &added["account"];
    assert!(
        account["key"]["state"] == "stored",
        "synthetic key not stored"
    );
    let id = account["id"].as_str().unwrap();
    let home = PathBuf::from(account["home"]["path"].as_str().unwrap());
    fs::copy(settings, home.join("settings.json")).unwrap();
    fs::write(
        home.join(".claude.json"),
        r#"{"hasCompletedOnboarding":true}"#,
    )
    .unwrap();
    let project = core.project("stand-in");
    let checkout = core.root.join(PROJECTS).join("stand-in");
    if arm == "forked-skill" {
        let skill = checkout.join(".claude/skills/bounds-fork");
        fs::create_dir_all(&skill).unwrap();
        fs::write(
            skill.join("SKILL.md"),
            concat!(
                "---\nname: bounds-fork\ndescription: Synthetic fixture\n",
                "context: fork\nagent: general-purpose\n---\n",
                "ADE1111_CHILD_fork. Return the synthetic answer.\n"
            ),
        )
        .unwrap();
    }
    for index in 0..4 {
        let mut fixture = String::new();
        for line in 0..1800 {
            use std::fmt::Write;
            writeln!(
                fixture,
                "fixture {index} item {line} repeated output from the read tool, local data for aggregate request growth across several tool results"
            )
            .unwrap();
        }
        fs::write(checkout.join(format!("fixture-{index}.txt")), fixture).unwrap();
    }

    checked(
        &mut core,
        "project.set_agent_mode",
        json!({"project_id":project,"mode":"team"}),
    );
    checked(
        &mut core,
        "account.project.set",
        json!({"project_id":project, "allowed":[{"account_id":id,"spend_cap":null}],
            "auto_move":false}),
    );
    let start = json!({
        "project_id":project,"role":{"key":"probe","title":"Probe"},
        "client":"claude_code","account_id":id,"cwd":{"kind":"project"},
        "control":{"set":"worker"},"prompt":"ADE1111_MAIN Measure the fixture."
    });
    let control = core.spending_probe_reply("agent.start", start.clone(), true);
    assert!(
        control["error"]["details"]["reason"].as_str() == Some("key_spending_off"),
        "ordinary launch did not hit the spending-off gate",
    );
    assert!(read(&progress)["messages"].as_u64().unwrap_or(0) == 0);
    println!("ADE1111 stage=unadmitted reason=key_spending_off messages=0");

    fs::write(&admission, id).unwrap();
    let started = checked(&mut core, "agent.start", start);
    let terminal = &started["terminal"]["id"];
    let generation = &started["terminal"]["generation"];
    assert!(terminal.is_string() && generation.is_u64());
    let binding = json!({
        "account":id, "terminal":terminal, "generation":generation, "project":project,
        "database":core.spending_probe_database(), "home":home, "checkout":checkout,
    });
    let temporary = dir.join("binding.next");
    fs::write(&temporary, binding.to_string()).unwrap();
    fs::rename(temporary, dir.join("binding.json")).unwrap();
    println!("ADE1111 stage=admitted");

    if arm == "restart" {
        wait("in-flight child before core crash", || {
            read(&progress)["child"].as_u64().unwrap_or(0) > 0
        });
        fs::write(dir.join("before-restart"), "").unwrap();
        wait("restart baseline", || dir.join("baseline-ready").exists());
        fs::remove_file(&admission).unwrap();
        core.restart_spending_probe();
        fs::write(dir.join("after-restart"), "").unwrap();
        wait("restart outcome sampled", || dir.join("sampled").exists());
    } else if arm == "idle" {
        wait("first turn ended", || {
            core.tab(terminal)["agent"]["state"] == "waiting_input"
                && read(&progress)["main"].as_u64().unwrap_or(0) > 0
        });
        for phase in ["idle-deny", "idle-grant"] {
            fs::write(dir.join(phase), "").unwrap();
            core.types(terminal, "ADE1111_IDLE Continue the fixture.");
            thread::sleep(Duration::from_millis(350));
            core.types(terminal, "\r");
            wait(phase, || dir.join(format!("{phase}-observed")).exists());
        }
    } else {
        wait("vendor and hook observations", || {
            dir.join("sampled").exists()
        });
    }
}
