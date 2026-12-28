//! Draft from the observed order in ADE-1133. Bind the modal and post-copy report shapes to
//! ownership_recording's hosted artifact before treating the replay as a recording.

use ade_platform::fake::Event;

use super::*;

const BEFORE: &str = "before@example.invalid";
const AFTER: &str = "after@example.invalid";
const MISMATCH: &str = "This session belongs to another account";
const COPY: &str = "Copy this session to";
const NEW_ID: &str = "018f0000-0000-7000-8000-000000000113";
const OWNER: &str = "session-owner";

fn matching_owner(line: &Value, account: &Value) -> bool {
    line["type"] == OWNER
        && line["accountUuid"] == account["accountUuid"]
        && line["organizationUuid"] == account["organizationUuid"]
}

pub(super) fn serve(process: &ProcCtx, home: &Path, args: &[&str]) -> bool {
    let Ok(account) = fs::read_to_string(home.join("ownership-scene.json")) else {
        return false;
    };
    let account: Value = serde_json::from_str(&account).unwrap();
    let Some(id) = args
        .windows(2)
        .find(|pair| pair[0] == "--resume")
        .map(|pair| pair[1])
    else {
        return false;
    };
    let source = home.join("projects/fixture").join(format!("{id}.jsonl"));
    let Ok(original) = fs::read_to_string(&source) else {
        return false;
    };
    let Some(last_owner) = original.lines().rev().find_map(|row| {
        let row = serde_json::from_str::<Value>(row).ok()?;
        (row["type"] == OWNER).then_some(row)
    }) else {
        return false;
    };
    if matching_owner(&last_owner, &account) {
        return false;
    }
    let login = account["email"].as_str().unwrap();
    let first = format!(
        "{MISMATCH}\r\nStarted as {BEFORE}\r\nLogged in as {login}\r\n\
         Exit Claude Code\r\nChange login\r\n❯ Copy to {login} and continue\r\n\
         enter to confirm · esc to exit\r\n"
    );
    if process.write_out(first.as_bytes()).is_err() || !confirmation_key(process) {
        return true;
    }
    let second = format!(
        "\x1b[2J\x1b[H{COPY} {login}?\r\nContinuing this conversation in a new account shares its history,\r\n\
         including the files that Claude read, with that account.\r\n❯ Continue\r\nGo Back\r\n\
         enter to confirm · esc to cancel\r\n"
    );
    if process.write_out(second.as_bytes()).is_err() || !confirmation_key(process) {
        return true;
    }
    let new_owner = json!({
        "type": OWNER, "accountUuid":account["accountUuid"],
        "organizationUuid":account["organizationUuid"], "sessionId":NEW_ID
    });
    let content = original
        .lines()
        .filter_map(|row| {
            let mut row: Value = serde_json::from_str(row).ok()?;
            if row["type"] == OWNER {
                return None;
            }
            row["sessionId"] = json!(NEW_ID);
            Some(format!("{row}\n"))
        })
        .collect::<String>();
    fs::write(
        source.with_file_name(format!("{NEW_ID}.jsonl")),
        format!("{content}{new_owner}\n"),
    )
    .unwrap();
    let _ = process.write_out(b"\x1b[2J\x1b[HCopy ready\r\n");
    let _ = process.sleep(Duration::from_secs(60));
    true
}

fn confirmation_key(process: &ProcCtx) -> bool {
    loop {
        match process.next_event(true, Duration::from_secs(30)) {
            Ok(Event::Input(bytes)) if bytes == b"\r" => return true,
            Ok(Event::Resize(_)) => continue,
            _ => return false,
        }
    }
}

fn scene(automatic: bool) -> (Setup, Value, PathBuf) {
    let mut setup = at_limit().expect("ownership replay runs on Linux");
    let original = setup.fixture.transcript(&setup.first);
    let owner =
        json!({"type":OWNER,"accountUuid":"source","organizationUuid":"source-org","email":BEFORE});
    let message = json!({"type":"user","message":{"role":"user","content":"An invented task"}});
    fs::write(&original, format!("{owner}\n{message}\n")).unwrap();
    let target = json!({"accountUuid":"target","organizationUuid":"target-org","email":AFTER});
    fs::write(
        setup.target_home.join("ownership-scene.json"),
        target.to_string(),
    )
    .unwrap();
    let moved = if automatic {
        ok(setup.fixture.read(
            "account.project.set",
            json!({"project_id":setup.fixture.project,"auto_move":true,
                "allowed":[{"account_id":setup.target,"spend_cap":null}]}),
        ));
        let id = poll("the automatic ownership move", || {
            setup.fixture.mv_row(
                "SELECT move_id FROM account_moves WHERE trigger = 'limit_prompt'",
                [],
            )
        });
        setup.fixture.mv_get(&id)
    } else {
        setup.start_move()
    };
    setup.fixture.mv_wait(&moved["move_id"], "verifying");
    let tab = setup.tab();
    let next = setup.generation() + 1;
    setup.fixture.mv_wait_generation(&tab, next);
    poll("the first ownership screen is drawn", || {
        terminal_has(&mut setup.fixture, &tab, MISMATCH).then_some(())
    });
    let carried = setup.carried();
    setup.resume_confirmed(next, &carried);
    let confirmed = poll("the target reported its resume", || {
        let state = setup.fixture.mv_tab(&tab);
        (state["agent"]["session"]["verification"] != "pending").then_some(state)
    });
    let move_state = setup.fixture.mv_get(&moved["move_id"])["state"].clone();
    println!(
        "ownership modal: generation={next} agent_state={} move_state={move_state}",
        confirmed["agent"]["state"]
    );
    (setup, moved, original)
}

fn terminal_has(fixture: &mut Fixture, tab: &Value, marker: &str) -> bool {
    let read = ok(fixture.read("terminal.read", json!({"terminal_id":tab,"lines":25})));
    read["lines"]
        .as_array()
        .unwrap()
        .iter()
        .any(|line| line.as_str().is_some_and(|line| line.contains(marker)))
}

#[test]
#[cfg(target_os = "linux")]
fn a_manual_move_must_not_show_free_while_the_ownership_dialog_is_open() {
    let (mut setup, _, _) = scene(false);
    let tab = setup.tab();
    assert_ne!(
        setup.fixture.mv_tab(&tab)["agent"]["state"],
        "waiting_input",
        "the old SessionStart must not make the role free while the ownership dialog is open"
    );
}

#[test]
#[cfg(target_os = "linux")]
fn an_automatic_move_must_not_show_free_while_the_ownership_dialog_is_open() {
    let (mut setup, _, _) = scene(true);
    let tab = setup.tab();
    assert_ne!(
        setup.fixture.mv_tab(&tab)["agent"]["state"],
        "waiting_input",
        "the old SessionStart must not make an automatic move free while the ownership dialog is open"
    );
}

#[test]
#[cfg(target_os = "linux")]
fn an_ownership_copy_must_keep_the_same_role_and_adopt_the_new_conversation() {
    let (mut setup, move_, original) = scene(false);
    let tab = setup.tab();
    let generation = setup.generation() + 1;
    let contents = fs::read(&original).unwrap();
    // On build 434 the original hook settles the move while the fake is waiting for a choice.
    let moved = setup.fixture.mv_wait(&move_["move_id"], "done");
    assert_eq!(moved["outcome"], "moved");
    let mut input = Typist::attach(&setup.fixture, &tab);
    ok(input.type_text(&setup.fixture, generation, "\r"));
    poll("the second ownership screen is drawn", || {
        terminal_has(&mut setup.fixture, &tab, COPY).then_some(())
    });
    ok(input.type_text(&setup.fixture, generation, "\r"));
    let copy = setup.carried().with_file_name(format!("{NEW_ID}.jsonl"));
    poll("the copy is written", || copy.is_file().then_some(()));
    assert_eq!(
        fs::read(original).unwrap(),
        contents,
        "the original conversation remains intact"
    );
    let recorded: Value = serde_json::from_str(include_str!("recorded.json")).unwrap();
    let mut status = recorded["statusline"].clone();
    status["session_id"] = json!(NEW_ID);
    status["transcript_path"] = json!(copy);
    setup.fixture.mv_report(&tab, generation, None, status);
    let observed = poll("the post-copy report changed the binding", || {
        let current = setup.fixture.mv_tab(&tab);
        (current["agent"]["session"]["verification"] == "unverified"
            || current["agent"]["session"]["id"] == NEW_ID)
            .then_some(current)
    });
    assert_eq!(
        observed["agent"]["session"]["id"], NEW_ID,
        "the copied conversation must become the same role's verified session"
    );
    assert_eq!(observed["agent"]["session"]["verification"], "verified");
}
