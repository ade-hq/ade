//! Synthetic ownership dialog and transcript from the reported copy sequence.
//! The hosted client runs did not establish when the dialog opens.

use std::{io::Write, num::NonZero};

use ade_platform::fake::Event;

use super::*;

const BEFORE: &str = "before@example.invalid";
const AFTER: &str = "after@example.invalid";
const MISMATCH: &str = "This session belongs to another account";
const COPY: &str = "Copy this session to";
const BEFORE_ORG: &str = "018f0000-0000-7000-8000-000000000118";
const AFTER_ORG: &str = "018f0000-0000-7000-8000-000000000119";
const NEW_ID: &str = "018f0000-0000-7000-8000-000000000113";
const OWNER: &str = "session-owner";
const READY: &str = "Resumed fixture conversation";
const MESSAGE: &str = "Please check the punctuation in the draft.";
const NEXT_MESSAGE: &str = "Please keep the second paragraph.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum DialogAt {
    Startup,
    FirstMessage,
    Never,
}

impl DialogAt {
    fn name(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::FirstMessage => "first_message",
            Self::Never => "never",
        }
    }
}

fn matching_owner(line: &Value, account: &Value) -> bool {
    line["type"] == OWNER
        && line["accountUuid"] == account["accountUuid"]
        && line["organizationUuid"] == account["organizationUuid"]
}

pub(super) fn add_status_owner(home: &Path, status: &mut Value) {
    let Ok(scene) = fs::read_to_string(home.join("ownership-scene.json")) else {
        return;
    };
    let account: Value = serde_json::from_str(&scene).unwrap();
    status["email"] = account
        .get("status_email")
        .unwrap_or(&account["email"])
        .clone();
    status["orgId"] = account["organizationUuid"].clone();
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
    let launch_prompt = args
        .windows(2)
        .find(|pair| pair[0] == "--")
        .map(|pair| pair[1]);
    let message = match account["dialog_at"].as_str() {
        Some("first_message") => {
            let message = if let Some(prompt) = launch_prompt {
                prompt.to_owned()
            } else {
                if process
                    .write_out(format!("{READY}\r\n").as_bytes())
                    .is_err()
                {
                    return true;
                }
                let Some(message) = submitted_message(process) else {
                    return true;
                };
                message
            };
            Some(message)
        }
        Some("never") => {
            let _ = process.write_out(format!("{READY}\r\n").as_bytes());
            let _ = process.sleep(Duration::from_secs(60));
            return true;
        }
        _ => launch_prompt.map(str::to_owned),
    };
    let login = account["email"].as_str().unwrap();
    let first = format!(
        "\x1b[2J\x1b[H{MISMATCH}\r\nStarted as {BEFORE}\r\nLogged in as {login}\r\n\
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
    let provenance = json!({"type":"derived-from","v":1,"sessionId":NEW_ID,"sessions":{
        "0":{"type":"claude_code_session","id":id,"via":"branch"},
        "1":{"type":"claude_code_session","id":id,"via":"fork"},
    }});
    let mut content = original
        .lines()
        .filter_map(|row| {
            let mut row: Value = serde_json::from_str(row).ok()?;
            if row["type"] == OWNER {
                return None;
            }
            row["forkedFrom"] = json!({"sessionId":id,"messageUuid":row["uuid"]});
            row["sessionId"] = json!(NEW_ID);
            Some(format!("{row}\n"))
        })
        .collect::<String>();
    if let Some(message) = message {
        let turn = json!({"type":"user","sessionId":NEW_ID,
            "message":{"role":"user","content":message}});
        for _ in 0..account["matching_rows"].as_u64().unwrap_or(1) {
            content.push_str(&format!("{turn}\n"));
        }
    }
    let copy = source.with_file_name(format!("{NEW_ID}.jsonl"));
    let mut transcript = fs::File::create(copy).unwrap();
    write!(transcript, "{new_owner}\n{provenance}\n{content}").unwrap();
    let _ = process.write_out(b"\x1b[2J\x1b[HCopy ready\r\n");
    while let Some(message) = submitted_message(process) {
        let turn = json!({"type":"user","sessionId":NEW_ID,
            "message":{"role":"user","content":message}});
        writeln!(transcript, "{turn}").unwrap();
    }
    true
}

fn submitted_message(process: &ProcCtx) -> Option<String> {
    let mut message = Vec::new();
    loop {
        match process.next_event(true, Duration::from_secs(30)).ok()? {
            Event::Input(bytes) => match bytes.split_last()? {
                (b'\r', before_enter) => {
                    message.extend_from_slice(before_enter);
                    return String::from_utf8(message).ok();
                }
                _ => message.extend(bytes),
            },
            Event::Resize(_) => continue,
            _ => return None,
        }
    }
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

fn prepared_scene(dialog_at: DialogAt, matches: bool) -> Option<(Setup, PathBuf)> {
    Some(prepare_scene(at_limit()?, dialog_at, matches))
}

fn prepare_scene(setup: Setup, dialog_at: DialogAt, matches: bool) -> (Setup, PathBuf) {
    let original = setup.fixture.transcript(&setup.first);
    let owner =
        json!({"type":OWNER,"accountUuid":"source","organizationUuid":BEFORE_ORG,"email":BEFORE});
    let message = json!({"type":"user","uuid":"018f0000-0000-7000-8000-000000000114",
        "message":{"role":"user","content":"An invented task"}});
    fs::write(&original, format!("{owner}\n{message}\n")).unwrap();
    let target = json!({"accountUuid":"target","organizationUuid":AFTER_ORG,"email":AFTER,
        "status_email":if matches { AFTER } else { BEFORE }, "dialog_at":dialog_at.name()});
    fs::write(
        setup.target_home.join("ownership-scene.json"),
        target.to_string(),
    )
    .unwrap();
    (setup, original)
}

fn copy_after_resume(setup: &mut Setup, generation: u64) -> PathBuf {
    let tab = setup.tab();
    let carried = setup.carried();
    setup.fixture.mv_wait_generation(&tab, generation);
    poll("the ownership question", || {
        (terminal_has(&mut setup.fixture, &tab, MISMATCH)
            || terminal_has(&mut setup.fixture, &tab, COPY)
            || terminal_has(&mut setup.fixture, &tab, "Copy ready"))
        .then_some(())
    });
    setup.resume_confirmed(generation, &carried);
    poll("the copy is written", || {
        (setup.fixture.mv_tab(&tab)["agent"]["session"]["verification"] == "verified"
            && terminal_has(&mut setup.fixture, &tab, "Copy ready"))
        .then_some(())
    });
    let copy = carried.with_file_name(format!("{NEW_ID}.jsonl"));
    setup
        .fixture
        .mv_resumed(&tab, generation, &json!(NEW_ID), &copy);
    poll("Claude binds the copied conversation", || {
        let current = setup.fixture.mv_tab(&tab);
        (current["agent"]["session"]["id"] == NEW_ID).then_some(())
    });
    copy
}

fn enable_automatic(setup: &Setup, approved: bool) {
    let fixture = &setup.fixture;
    let mut editor = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "account_plan"]);
    fixture.core.write(&mut *editor, &greeting);
    assert_eq!(
        fixture.core.read(&mut *editor)["features"],
        greeting["features"]
    );
    let revision = ok(fixture.core.request(
        &mut *editor,
        10,
        "account.plan.get",
        json!({"project_id":fixture.project}),
    ))["revision"]
        .clone();
    let approval = if approved {
        json!([setup.target])
    } else {
        json!([])
    };
    fixture.core.write(
        &mut *editor,
        &json!({"t":"req","id":11,"op":"account.plan.set",
            "args":{"project_id":fixture.project,"revision":revision,
            "claude_copy_accounts":approval,
            "plan":{"auto_move":true,"overflow":[],"allowed":[{"account_id":setup.target,
                "spend_cap":null,"limit_share_percent":null,"five_hour_share_percent":null}]}}}),
    );
    ok(fixture.core.read(&mut *editor));
}

fn scene(automatic: bool, dialog_at: DialogAt) -> Option<(Setup, Value, PathBuf)> {
    let (mut setup, original) = prepared_scene(dialog_at, dialog_at != DialogAt::Startup)?;
    let moved = if automatic {
        enable_automatic(&setup, true);
        let id = poll("the automatic ownership move", || {
            setup.fixture.mv_row(
                "SELECT move_id FROM account_moves WHERE from_account_id != to_account_id",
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
    let marker = if dialog_at == DialogAt::Startup {
        MISMATCH
    } else {
        READY
    };
    poll("the resumed client's first screen is drawn", || {
        terminal_has(&mut setup.fixture, &tab, marker).then_some(())
    });
    let carried = setup.carried();
    setup.resume_confirmed(next, &carried);
    let confirmed = poll("the target reported its resume", || {
        let state = setup.fixture.mv_tab(&tab);
        (state["agent"]["session"]["verification"]
            .as_str()
            .is_some_and(|value| value != "pending"))
        .then_some(state)
    });
    let move_state = setup.fixture.mv_get(&moved["move_id"])["state"].clone();
    println!(
        "ownership modal: generation={next} agent_state={} move_state={move_state}",
        confirmed["agent"]["state"]
    );
    Some((setup, moved, original))
}

fn terminal_has(fixture: &mut Fixture, tab: &Value, marker: &str) -> bool {
    let core = &fixture.core;
    let mut connection = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts"]);
    core.write(&mut *connection, &greeting);
    assert_eq!(core.read(&mut *connection)["t"], "welcome");
    core.write(
        &mut *connection,
        &json!({"t":"req","id":31,"op":"terminal.attach",
            "args":{"terminal_id":tab,"mode":"view"}}),
    );

    let (size, bytes) = core.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut size = Value::Null;
            let mut bytes = Vec::new();
            loop {
                let len = connection.read_u32().await.unwrap() as usize;
                let kind = connection.read_u8().await.unwrap();
                let mut body = vec![0; len - 1];
                connection.read_exact(&mut body).await.unwrap();
                if kind != 0 {
                    // Snapshot chunk: kind 2, final flag in bit 0, payload after the header.
                    if body[0] == 2 {
                        bytes.extend_from_slice(&body[16..]);
                        if body[1] & 1 == 1 {
                            return (size, bytes);
                        }
                    }
                    continue;
                }
                let frame: Value = serde_json::from_slice(&body).unwrap();
                assert_ne!(frame["ok"], false, "terminal.attach: {frame}");
                if frame["name"] == "stream.snapshot" {
                    size = frame["data"].clone();
                    if size["bytes"] == 0 {
                        return (size, bytes);
                    }
                }
            }
        })
        .await
        .expect("bounded terminal snapshot")
    });
    let dimension = |name: &str| {
        let value = u16::try_from(size[name].as_u64().unwrap()).unwrap();
        NonZero::new(value).unwrap()
    };
    let cols = dimension("cols");
    let mut parser = vt100::Parser::new(dimension("rows"), cols, 0);
    parser.process(&bytes);
    parser
        .screen()
        .rows(0, cols.get())
        .any(|line| line.contains(marker))
}

fn message_count(path: &Path, message: &str) -> usize {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|row| row["type"] == "user" && row["message"]["content"] == message)
        .count()
}

fn dispatch_letter(setup: &mut Setup) -> Value {
    let fixture = &mut setup.fixture;
    let project = fixture.project.clone();
    fixture
        .db()
        .execute(
            "UPDATE projects SET agent_mode = 'team' WHERE id = ?1",
            [&project],
        )
        .unwrap();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "tasks", "control"]);
    let mut connection = fixture.core.connect();
    fixture.core.write(&mut *connection, &greeting);
    assert_eq!(
        fixture.core.read(&mut *connection)["features"],
        greeting["features"]
    );
    fixture.connection = connection;
    ok(fixture.read(
        "task.policy.set",
        json!({"project_id":project,"policy":{
            "prefix":"FIXTURE","target":{"branch":"main","remote":null},
            "independence":"role","max_review_rounds":2,
            "handin":{"pushed":false,"ci":{"mode":"none"}},"ci":{"mode":"none"},
            "refuse_attribution":false,"require_files_named":false
        }}),
    ));
    let task = ok(fixture.write(
        "task.create",
        json!({"project_id":project,
        "title":"Check the draft", "kind":"research"}),
    ))["task"]["id"]
        .clone();
    let assigned = ok(fixture.write(
        "task.dispatch",
        json!({"task_id":task,"purpose":"work",
        "to":{"kind":"role","role_id":setup.first["role"]["id"]}}),
    ));
    assert!(
        assigned["assignment_id"].is_string(),
        "the dispatch must leave its letter in the inbox: {assigned}"
    );
    let assignment = assigned["assignment_id"].as_str().unwrap();
    queued_dispatch(fixture, assignment)
}

fn queued_dispatch(fixture: &Fixture, assignment: &str) -> Value {
    fixture
        .mv_row(
            "SELECT json_array(id, state, json_extract(notice, '$.assignment_id'))
         FROM messages WHERE json_extract(notice, '$.assignment_id') = ?1
         AND json_extract(notice, '$.event') = 'dispatched'",
            [assignment],
        )
        .map(|row| serde_json::from_str(row.as_str().unwrap()).unwrap())
        .unwrap()
}

fn launch_prompt(setup: &Setup) -> String {
    let launches = setup.claude.launches.lock().unwrap();
    assert_eq!(
        launches.len(),
        2,
        "the source and one successor must have launched"
    );
    launches[1]
        .args
        .windows(2)
        .find(|pair| pair[0] == "--")
        .unwrap()[1]
        .clone()
}

fn ambiguous_copy(setup: &Setup) {
    let path = setup.target_home.join("ownership-scene.json");
    let mut scene: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    scene["matching_rows"] = json!(2);
    fs::write(path, scene.to_string()).unwrap();
}

fn queued_letter_survives_copy(ambiguous: bool) {
    let Some((mut setup, original)) = prepared_scene(DialogAt::FirstMessage, true) else {
        return;
    };
    let source = fs::read(&original).unwrap();
    if ambiguous {
        ambiguous_copy(&setup);
    }
    let letter = dispatch_letter(&mut setup);
    assert_eq!(letter[1], "queued");
    let assignment = letter[2].as_str().unwrap();
    let tab = setup.tab();
    let generation = setup.generation();
    let mut relaunch = setup.fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "control"]);
    setup.fixture.core.write(&mut *relaunch, &greeting);
    assert_eq!(
        setup.fixture.core.read(&mut *relaunch)["features"],
        greeting["features"]
    );
    setup.fixture.core.write(
        &mut *relaunch,
        &json!({"t":"req","id":51,"op":"agent.relaunch",
        "op_id":Uuid::now_v7(),"args":{"role_id":setup.first["role"]["id"],
        "expect_generation":generation,"session":"resume","account_id":setup.target}}),
    );

    let copy = copy_after_resume(&mut setup, generation + 1);
    loop {
        let frame = mv_frame(&setup.fixture.core, &mut *relaunch);
        if frame["t"] == "res" && frame["id"] == 51 {
            ok(frame);
            break;
        }
    }
    let prompt = launch_prompt(&setup);
    assert!(
        prompt.contains("ade mail inbox"),
        "the relaunched role must be told about its queued dispatch"
    );
    let current = setup.fixture.mv_tab(&tab);
    assert_eq!(
        current["agent"]["notes"]
            .as_array()
            .unwrap()
            .contains(&json!("ownership_delivery_unconfirmed")),
        ambiguous,
        "only a single matching row proves that the dispatch prompt arrived"
    );
    assert_eq!(message_count(&copy, &prompt), if ambiguous { 2 } else { 1 });
    assert_eq!(fs::read(original).unwrap(), source);
    assert_eq!(
        queued_dispatch(&setup.fixture, assignment),
        letter,
        "copying the conversation must leave the same queued letter for the role to read"
    );
    let duplicates: i64 = setup
        .fixture
        .db()
        .query_row(
            "SELECT count(*) FROM messages WHERE json_extract(notice, '$.assignment_id') = ?1
         AND json_extract(notice, '$.event') = 'dispatched'",
            [assignment],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(duplicates, 1, "the relaunch must not send the letter twice");
}

#[test]
fn a_dispatched_letter_stays_queued_when_the_resume_prompt_is_proved_in_the_copy() {
    queued_letter_survives_copy(false);
}

#[test]
fn an_ambiguous_copy_does_not_acknowledge_or_send_a_dispatched_letter_again() {
    queued_letter_survives_copy(true);
}

fn recovers_at_the_limit(ambiguous: bool) {
    let moving = moving_with(
        "move_confirm_ms = 120000\nrecovery_confirm_ms = 3000\nrecovery_watch_ms = 300\nrecovery_retry_ms = 10\n".into(),
        None,
    );
    let Some(setup) = at_limit_in(moving) else {
        return;
    };
    let (mut setup, original) = prepare_scene(setup, DialogAt::FirstMessage, true);
    if ambiguous {
        ambiguous_copy(&setup);
    }
    let source = fs::read(&original).unwrap();
    let letter = dispatch_letter(&mut setup);
    let assignment = letter[2].as_str().unwrap();
    let role = setup.first["role"]["id"].clone();
    let terminal = setup.tab();
    let generation = setup.generation();
    let stored_generation = i64::try_from(generation).unwrap();
    setup.claude.says(&setup.fixture.account_home, Usage::Full);
    ok(setup.fixture.read(
        "account.update",
        json!({"account_id":setup.source,"overage":"none"}),
    ));
    ok(setup.fixture.read(
        "role.recovery.set",
        json!({"role_id":role,
        "on_reboot":false,"on_reset":true,"on_crash":false,"authority":"ade","expect_revision":0}),
    ));
    let db = setup.fixture.db();
    let limit: String = db.query_row(
        "SELECT json_extract(launch, '$.adapter.binding.limit') FROM generations WHERE terminal_id=?1 AND n=?2",
        params![terminal.as_str().unwrap(), stored_generation], |row| row.get(0),
    ).unwrap();
    setup.fixture.recover(&setup.first, true, || {
        db.execute_batch("DELETE FROM recovery_marks; DELETE FROM recovery_drains;")
            .unwrap();
        db.execute(
            "UPDATE generations SET launch = json_set(launch, '$.adapter.binding.state', 'at_limit',
             '$.adapter.binding.limit', json(?3)) WHERE terminal_id=?1 AND n=?2",
            params![terminal.as_str().unwrap(), stored_generation, limit],
        ).unwrap();
    });
    enable_automatic(&setup, true);
    let copy = copy_after_resume(&mut setup, generation + 1);
    let prompt = launch_prompt(&setup);
    assert!(
        prompt.contains("ade mail inbox"),
        "the post-limit recovery tells the role about its queued dispatch"
    );
    assert_eq!(message_count(&copy, &prompt), if ambiguous { 2 } else { 1 });
    assert_eq!(queued_dispatch(&setup.fixture, assignment), letter);
    assert_eq!(fs::read(original).unwrap(), source);

    let expected = if ambiguous {
        "unconfirmed"
    } else {
        "delivered"
    };
    let bound = Instant::now() + Duration::from_secs(20);
    let continuation = loop {
        let history = ok(setup
            .fixture
            .read("role.recovery.history", json!({"role_id":role})));
        let entries: Vec<_> = history["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["kind"] == "continuation")
            .map(|entry| entry["reason"].clone())
            .collect();
        if entries.len() >= 2 {
            break entries;
        }
        assert!(
            Instant::now() < bound,
            "the recovery has no message decision: {history}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        continuation,
        [json!("sent"), json!(expected)],
        "the recovery must judge the continuation against the new transcript"
    );
    assert_eq!(
        setup.claude.launches(),
        2,
        "the recovery must not start a second copy or resend its line"
    );
    assert_eq!(
        setup.fixture.mv_tab(&terminal)["agent"]["session"]["id"],
        NEW_ID
    );
    assert_eq!(queued_dispatch(&setup.fixture, assignment), letter);
}

#[test]
fn post_limit_recovery_proves_the_continuation_in_the_new_conversation() {
    recovers_at_the_limit(false);
}

#[test]
fn post_limit_recovery_does_not_resend_an_ambiguous_continuation() {
    recovers_at_the_limit(true);
}

#[test]
fn a_manual_move_must_not_show_free_while_the_ownership_dialog_is_open() {
    let Some((mut setup, _, _)) = scene(false, DialogAt::Startup) else {
        return;
    };
    let tab = setup.tab();
    assert_ne!(
        setup.fixture.mv_tab(&tab)["agent"]["state"],
        "waiting_input",
        "the old SessionStart must not make the role free while the ownership dialog is open"
    );
}

#[test]
fn an_automatic_move_must_not_show_free_while_the_ownership_dialog_is_open() {
    let Some((mut setup, _, _)) = scene(true, DialogAt::Startup) else {
        return;
    };
    let tab = setup.tab();
    assert_ne!(
        setup.fixture.mv_tab(&tab)["agent"]["state"],
        "waiting_input",
        "the old SessionStart must not make an automatic move free while the ownership dialog is open"
    );
}

#[test]
fn an_automatic_move_waits_for_copy_approval_without_stopping_the_source() {
    let Some((mut setup, _)) = prepared_scene(DialogAt::Startup, true) else {
        return;
    };
    let tab = setup.tab();
    let generation = setup.generation();
    enable_automatic(&setup, false);
    let refused = poll("the automatic move reaches the ownership decision", || {
        let id = setup.fixture.mv_row(
            "SELECT move_id FROM account_moves WHERE state IN ('verifying','failed') ORDER BY created_at DESC LIMIT 1",
            [],
        )?;
        Some(setup.fixture.mv_get(&id))
    });
    assert_eq!(
        refused["failure"]["details"]["reason"], "claude_copy_approval",
        "the automatic move must wait for permission to copy the conversation",
    );
    let current = setup.fixture.mv_tab(&tab);
    assert_eq!(current["generation"], generation);
    assert_eq!(current["state"], "running");
}

#[test]
fn granting_copy_approval_retries_the_same_limit_prompt_once() {
    let Some((mut setup, _)) = prepared_scene(DialogAt::Startup, true) else {
        return;
    };
    let previous = setup.generation();
    let tab = setup.tab();
    enable_automatic(&setup, false);
    poll("the limit move waits for approval", || {
        let move_id = setup.fixture.mv_row(
            "SELECT move_id FROM account_moves WHERE state = 'failed' ORDER BY created_at DESC LIMIT 1",
            [],
        )?;
        (setup.fixture.mv_get(&move_id)["failure"]["details"]["reason"] == "claude_copy_approval")
            .then_some(())
    });
    assert_eq!(setup.fixture.mv_tab(&tab)["generation"], previous);
    assert_eq!(setup.claude.launches(), 1);

    enable_automatic(&setup, true);
    copy_after_resume(&mut setup, previous + 1);
    assert_eq!(
        setup.claude.launches(),
        2,
        "the same limit moves once after approval"
    );
    assert_eq!(setup.fixture.mv_tab(&tab)["generation"], previous + 1);
}

#[test]
fn approving_a_copy_does_not_approve_extra_charges() {
    let Some((mut setup, _)) = prepared_scene(DialogAt::Startup, true) else {
        return;
    };
    let tab = setup.tab();
    ok(setup.fixture.read(
        "account.update",
        json!({"account_id":setup.target,"overage":"possible"}),
    ));
    enable_automatic(&setup, true);
    let stopped = poll("the source stops after the move is refused", || {
        let row = setup.fixture.mv_tab(&tab);
        (row["state"] == "exited").then_some(row)
    });
    // The generation's end clears the block from the tab, but keeps its decision.
    let reason = setup
        .fixture
        .mv_row(
            "SELECT json_extract(skip.value, '$.reason')
             FROM account_move_blocks AS block, json_each(block.skipped) AS skip
             WHERE block.terminal_id = ?1 AND json_extract(skip.value, '$.account_id') = ?2
             ORDER BY block.created_at DESC, block.block_id DESC LIMIT 1",
            params![tab.as_str().unwrap(), setup.target.as_str().unwrap()],
        )
        .expect("the stored billing decision for this tab and target");
    assert_eq!(
        reason, "metered",
        "copy approval must leave the billing refusal in place"
    );
    assert_eq!(
        setup.claude.launches(),
        1,
        "copy approval alone must never start a metered successor"
    );
    assert_eq!(stopped["generation"], setup.generation());
}

#[test]
fn an_ownership_copy_must_keep_the_same_role_and_adopt_the_new_conversation() {
    let Some((mut setup, move_, original)) = scene(false, DialogAt::FirstMessage) else {
        return;
    };
    let tab = setup.tab();
    let generation = setup.generation() + 1;
    let contents = fs::read(&original).unwrap();
    let moved = setup.fixture.mv_wait(&move_["move_id"], "done");
    assert_eq!(moved["outcome"], "moved");
    let mut input = Typist::attach(&setup.fixture, &tab);
    ok(input.type_text(&setup.fixture, generation, &format!("{MESSAGE}\r")));
    let copy = setup.carried().with_file_name(format!("{NEW_ID}.jsonl"));
    poll("the copy is written", || {
        terminal_has(&mut setup.fixture, &tab, "Copy ready").then_some(())
    });
    assert_eq!(
        message_count(&copy, MESSAGE),
        1,
        "the triggering message belongs to the copy exactly once"
    );
    assert_eq!(
        fs::read(original).unwrap(),
        contents,
        "the original conversation remains intact"
    );
    let recorded: Value = serde_json::from_str(include_str!("recorded.json")).unwrap();
    let mut status = recorded["statusline"].clone();
    status["session_id"] = json!(NEW_ID);
    status["transcript_path"] = json!(&copy);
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
    ok(input.type_text(&setup.fixture, generation, &format!("{NEXT_MESSAGE}\r")));
    poll("the next message reaches the copied conversation", || {
        (message_count(&copy, NEXT_MESSAGE) == 1).then_some(())
    });
    assert_eq!(
        message_count(&copy, MESSAGE),
        1,
        "adopting the copy must not send the original message again"
    );
}

#[test]
fn a_resume_without_an_ownership_question_keeps_the_original_session() {
    let Some((mut setup, move_, _)) = scene(false, DialogAt::Never) else {
        return;
    };
    let moved = setup.fixture.mv_wait(&move_["move_id"], "done");
    assert_eq!(moved["outcome"], "moved");
    let tab = setup.tab();
    let current = setup.fixture.mv_tab(&tab);
    assert_eq!(
        current["agent"]["session"]["id"],
        Fixture::mv_session(&setup.first)
    );
    assert_eq!(current["agent"]["session"]["verification"], "verified");
}

#[test]
fn a_stopped_role_can_continue_the_proven_copy_of_its_conversation() {
    let Some((mut setup, move_, _)) = scene(false, DialogAt::Never) else {
        return;
    };
    setup.fixture.mv_wait(&move_["move_id"], "done");
    let tab = setup.tab();
    let generation = setup.generation() + 1;
    let cwd = setup.fixture.mv_tab(&tab)["cwd"]
        .as_str()
        .unwrap()
        .to_owned();
    let slug: String = cwd
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    let history = setup.target_home.join("projects").join(slug);
    fs::create_dir_all(&history).unwrap();
    let owner = json!({"type":OWNER, "organizationUuid":AFTER_ORG, "accountUuid":"target"});
    let ancestry = json!({"type":"derived-from","v":1,"sessions":{
        "0":{"type":"claude_code_session","id":Fixture::mv_session(&setup.first),"via":"branch"},
    }});
    let at = "2026-12-01T10:00:00+00:00";
    let message = json!({"type":"user","sessionId":NEW_ID,"cwd":cwd,"timestamp":at,
        "message":{"role":"user","content":"An invented conversation"}});
    fs::write(
        history.join(format!("{NEW_ID}.jsonl")),
        format!("{owner}\n{ancestry}\n{message}\n"),
    )
    .unwrap();
    let project = setup.fixture.project.clone();
    let query = json!({"project_id":project,
        "past_sessions":{"client":"claude_code","role_key":"agent"}});
    let listed = ok(setup.fixture.read("terminal.list", query.clone()));
    assert!(listed["past_sessions"].get("ownership_copy").is_none());
    ok(setup.fixture.write(
        "agent.stop",
        json!({"role_id":setup.first["role"]["id"],"expect_generation":generation}),
    ));
    let listed = ok(setup.fixture.read("terminal.list", query));
    let found = &listed["past_sessions"]["ownership_copy"];
    assert_eq!(
        found["session"]["session_id"], NEW_ID,
        "the stopped role must offer the copy rather than the old conversation"
    );
    assert_eq!(found["last_message_at"], at);
    assert_eq!(
        setup.claude.launches(),
        2,
        "the offer must leave the role stopped"
    );
    let resumed = ok(setup.fixture.write(
        "agent.start",
        json!({"project_id":project,"role":{"key":"agent"},"client":"claude_code",
            "resume_past":found["session"]}),
    ));
    assert_eq!(resumed["role"]["id"], setup.first["role"]["id"]);
    assert_eq!(resumed["terminal"]["generation"], generation + 1);
    // The fake PTY reports its creation before the client thread records its arguments.
    poll("the third launch after agent.start", || {
        (setup.claude.launches() >= 3).then_some(())
    });
    let launches = setup.claude.launches.lock().unwrap();
    assert!(
        launches[2]
            .args
            .windows(2)
            .any(|args| args[0] == "--resume" && args[1] == NEW_ID),
        "{} launches, third arguments: {:?}",
        launches.len(),
        launches[2].args
    );
}

#[test]
fn a_later_confirmed_turn_allows_a_second_move_without_confirming_the_first_message() {
    let Some((mut setup, first_move, _)) = scene(false, DialogAt::FirstMessage) else {
        return;
    };
    let tab = setup.tab();
    let generation = setup.generation() + 1;
    setup.fixture.mv_wait(&first_move["move_id"], "done");
    let mut input = Typist::attach(&setup.fixture, &tab);
    ok(input.type_text(&setup.fixture, generation, &format!("{MESSAGE}\r")));
    poll("the copy is written", || {
        terminal_has(&mut setup.fixture, &tab, "Copy ready").then_some(())
    });
    let copy = setup.carried().with_file_name(format!("{NEW_ID}.jsonl"));
    setup
        .fixture
        .mv_resumed(&tab, generation, &json!(NEW_ID), &copy);
    let uncertain = |row: &Value| {
        row["agent"]["notes"]
            .as_array()
            .unwrap()
            .contains(&json!("ownership_delivery_unconfirmed"))
    };
    poll("the manual line has no delivery receipt", || {
        let row = setup.fixture.mv_tab(&tab);
        (row["agent"]["session"]["id"] == NEW_ID && uncertain(&row)).then_some(())
    });
    ok(input.type_text(&setup.fixture, generation, &format!("{NEXT_MESSAGE}\r")));
    poll("the next message reached the copy", || {
        (message_count(&copy, NEXT_MESSAGE) == 1).then_some(())
    });
    drop(input);
    for event in ["UserPromptSubmit", "Stop"] {
        setup.fixture.mv_report(&tab,generation,Some(event),json!({
            "hook_event_name":event,"session_id":NEW_ID,"transcript_path":copy,"prompt":NEXT_MESSAGE
        }));
    }
    let copied = json!({"terminal":setup.fixture.mv_tab(&tab)});
    // Typed input suppresses idle notifications for five seconds. Keep
    // reporting idle across that guard, then allow the normal response time.
    let deadline = Instant::now() + Duration::from_secs(5) + BOUND;
    loop {
        setup.fixture.mv_report(
            &tab,
            generation,
            Some("Notification"),
            json!({"hook_event_name":"Notification","notification_type":"idle_prompt","session_id":NEW_ID}),
        );
        let row = setup.fixture.mv_tab(&tab);
        if !row["agent"]["idle_confirmed_at"].is_null() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no confirmed idle after the later prompt: {row}"
        );
        std::thread::sleep(Duration::from_secs(1));
    }
    assert!(uncertain(&setup.fixture.mv_tab(&tab)));
    setup.fixture.mv_at_limit(&copied);
    let (third, home) = setup.fixture.mv_account("claude-third", "none");
    let next = ok(setup.fixture.mv_move(&copied, generation, &third))["move"].clone();
    assert_eq!(next["vendor_session_id"], NEW_ID);
    setup.fixture.mv_wait_generation(&tab, generation + 1);
    let transcript = home
        .join("projects/fixture")
        .join(format!("{NEW_ID}.jsonl"));
    setup
        .fixture
        .mv_resumed(&tab, generation + 1, &json!(NEW_ID), &transcript);
    let done = setup.fixture.mv_wait(&next["move_id"], "done");
    assert_eq!(done["outcome"], "moved");
    assert_eq!(done["to_account_id"], third);
    assert_eq!(message_count(&transcript, MESSAGE), 1);
}
