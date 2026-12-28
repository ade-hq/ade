//! Hosted recording through the real core. Only synthetic identity and session metadata is saved.

use std::io::Write;

use super::*;

const BEFORE_LOGIN: &str = "before@example.invalid";
const AFTER_LOGIN: &str = "after@example.invalid";
const AFTER_ACCOUNT: &str = "00000000-0000-4000-8000-000000000003";
const AFTER_ORG: &str = "00000000-0000-4000-8000-000000000004";
const MISMATCH: &str = "This session belongs to another account";
const DISCLOSURE: &str = "Continuing this conversation in a new account shares its history, including the files that Claude read, with that account.";

pub(super) fn identity(word: &str) -> (&'static str, &'static str, &'static str) {
    if word.starts_with("ownership-before-") {
        (ACCOUNT, ORGANIZATION, BEFORE_LOGIN)
    } else if word.starts_with("ownership-after-") {
        (AFTER_ACCOUNT, AFTER_ORG, AFTER_LOGIN)
    } else {
        (ACCOUNT, ORGANIZATION, "owner@example.invalid")
    }
}

fn observation(case: &str, phase: &str, result: Value) {
    let path = PathBuf::from(std::env::var_os("ADE_OWNERSHIP_EVIDENCE").unwrap());
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path.join(format!("{case}.jsonl")))
        .unwrap();
    let entry = json!({"phase":phase,"observation": result});
    writeln!(file, "{entry}").unwrap();
    println!("{case}: {entry}");
}

fn wait<T>(label: &str, mut read: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(value) = read() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out at {label}");
        thread::sleep(Duration::from_millis(200));
    }
}

fn session_file(home: &Path, session: &str) -> Option<PathBuf> {
    fs::read_dir(home.join("projects"))
        .ok()?
        .filter_map(Result::ok)
        .map(|dir| dir.path().join(format!("{session}.jsonl")))
        .find(|file| file.is_file())
}

fn transcript_shape(file: &Path, target: &str, original_id: Option<&str>) -> Option<Value> {
    let data = fs::read_to_string(file).ok()?;
    let (account, organization, _) = identity(target);
    let rows = data
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(serde_json::from_str::<Value>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let mut types = std::collections::BTreeMap::new();
    let mut owners = 0;
    let mut matching_owners = 0;
    let mut branch_rows = 0;
    let mut fork_rows = 0;
    let mut copied_rows = 0;
    let mut linked_copied_rows = 0;
    for row in &rows {
        if let Some(kind) = row["type"].as_str() {
            *types.entry(kind).or_insert(0) += 1;
            if kind == "session-owner" {
                owners += 1;
                if row["accountUuid"] == account && row["organizationUuid"] == organization {
                    matching_owners += 1;
                }
            }
            if let Some(original_id) = original_id {
                if kind == "derived-from" {
                    for origin in row["sessions"]
                        .as_object()
                        .into_iter()
                        .flat_map(|obj| obj.values())
                    {
                        if origin["type"] == "claude_code_session" && origin["id"] == original_id {
                            match origin["via"].as_str() {
                                Some("branch") => branch_rows += 1,
                                Some("fork") => fork_rows += 1,
                                _ => {}
                            }
                        }
                    }
                }
                if matches!(kind, "user" | "assistant") {
                    copied_rows += 1;
                    let from = &row["forkedFrom"];
                    if from["sessionId"] == original_id
                        && from["messageUuid"]
                            .as_str()
                            .is_some_and(|uuid| !uuid.is_empty())
                    {
                        linked_copied_rows += 1;
                    }
                }
            }
        }
    }
    Some(json!({
        "row_types":types, "owner_rows":owners, "matching_owner_rows":matching_owners,
        "branch_rows":branch_rows, "fork_rows":fork_rows,
        "message_rows":copied_rows, "linked_message_rows":linked_copied_rows,
    }))
}

fn runtime(tab: &Value) -> Value {
    let agent = &tab["agent"];
    json!({
        "generation":tab["generation"], "process_state":tab["state"], "exit":tab["exit"],
        "agent_state":agent["state"], "binding":agent["session"],
    })
}

fn hooks(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

// Record the vendor's menu wording without logging text above or beside the dialog.
fn menu(screen: &str) -> Vec<&str> {
    let rows = screen.lines().map(str::trim);
    rows.filter(|row| {
        let row = row.trim_start_matches('❯').trim();
        row == MISMATCH
            || row == "Exit Claude Code"
            || row == "Change login"
            || row == "Continue"
            || row == "Go Back"
            || row.starts_with("enter to confirm · esc to ")
            || (row.ends_with("@example.invalid")
                && (row.starts_with("Started as ") || row.starts_with("Logged in as ")))
            || (row.starts_with("Copy to ") && row.ends_with("@example.invalid and continue"))
            || (row.starts_with("Copy this session to ") && row.ends_with("@example.invalid?"))
    })
    .collect()
}

fn dialog_focus(screen: &str, target: &str, confirm: bool) -> Option<usize> {
    let (_, _, login) = identity(target);
    let title = if confirm {
        format!("Copy this session to {login}?")
    } else {
        MISMATCH.to_owned()
    };
    let mut rows = screen.lines().map(str::trim).filter(|row| !row.is_empty());
    let earlier = rows
        .by_ref()
        .take_while(|row| *row != title)
        .collect::<Vec<_>>();
    if earlier
        .iter()
        .any(|row| *row == MISMATCH || row.starts_with("Copy this session to "))
        && !confirm
    {
        return None;
    }
    let mut rows: Vec<_> = rows.collect();
    let footer = if confirm {
        "enter to confirm · esc to cancel"
    } else {
        "enter to confirm · esc to exit"
    };
    if rows.pop()? != footer {
        return None;
    }
    let count = if confirm { 2 } else { 3 };
    let options = rows.split_off(rows.len().checked_sub(count)?);
    let labels: Vec<_> = options
        .iter()
        .map(|row| row.strip_prefix('❯').unwrap_or(row).trim())
        .collect();
    if confirm {
        if rows.join(" ") != DISCLOSURE || labels != ["Continue", "Go Back"] {
            return None;
        }
    } else if rows
        != [
            format!("Started as {BEFORE_LOGIN}"),
            format!("Logged in as {login}"),
        ]
        || labels
            != [
                "Exit Claude Code",
                "Change login",
                &format!("Copy to {login} and continue"),
            ]
    {
        return None;
    }
    let mut focus = options
        .iter()
        .enumerate()
        .filter(|(_, row)| row.starts_with('❯'));
    let (at, _) = focus.next()?;
    focus.next().is_none().then_some(at)
}

struct Capture(PathBuf);

impl Capture {
    fn new(target: &str) -> Self {
        let dir = PathBuf::from(std::env::var_os("ADE_OWNERSHIP_EVIDENCE").unwrap()).join(target);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn screen(&self, core: &mut Core, tab: &Value, step: &str) -> String {
        let screen = core.screen(tab);
        fs::write(self.0.join(format!("{step}.txt")), &screen).unwrap();
        screen
    }

    fn send(&self, core: &mut Core, tab: &Value, step: &str, keys: &str) {
        fs::write(self.0.join(format!("{step}.bin")), keys.as_bytes()).unwrap();
        core.types(tab, keys);
    }
}

fn key_at_dialog(
    capture: &Capture,
    core: &mut Core,
    tab: &Value,
    target: &str,
    confirm: bool,
    wanted: usize,
) {
    let stage = if confirm {
        "06-copy-confirmation"
    } else {
        "05-ownership-dialog"
    };
    for step in 0..3 {
        let before = capture.screen(core, tab, &format!("{stage}-{step}-before"));
        let current = dialog_focus(&before, target, confirm)
            .expect("complete dialog must still name the selected target login");
        let key = if current == wanted {
            "\r"
        } else if current < wanted {
            "\x1b[B"
        } else {
            "\x1b[A"
        };
        capture.send(core, tab, &format!("{stage}-{step}-input"), key);
        if current == wanted {
            capture.screen(core, tab, &format!("{stage}-{step}-after"));
            return;
        }
        wait("the checked option changed", || {
            let screen = capture.screen(core, tab, &format!("{stage}-{step}-after"));
            let at = dialog_focus(&screen, target, confirm)?;
            (at != current).then_some(at)
        });
    }
    panic!("the checked option never reached its expected row");
}

fn finished_relaunch(case: &str, pending: &mut Option<thread::JoinHandle<Value>>) {
    if pending
        .as_ref()
        .is_some_and(thread::JoinHandle::is_finished)
    {
        let result = pending.take().unwrap().join().expect("relaunch IPC");
        observation(case, "relaunch-answer", result.clone());
        assert_eq!(
            result["ok"], true,
            "the synthetic account relaunch was refused"
        );
    }
}

fn record(case: &str, at_limit: bool) {
    let service = stand_in();
    let mut core = core();
    let capture = Capture::new(case);
    let before = &format!("ownership-before-{case}");
    let target = &format!("ownership-after-{case}");
    let (first, first_home) = account(&mut core, before);
    let (second, second_home) = account(&mut core, target);
    assert_ne!(first, second);
    assert_ne!(first_home, second_home);
    // The owner's declaration belongs to the signed-in identity. Give it after the first
    // sign-in has been observed, as a person can do on the account page.
    for id in [&first, &second] {
        let changed = core.read("account.update", json!({"account_id":id, "overage":"none"}));
        assert_eq!(changed["account"]["kind"], "subscription");
        assert_eq!(changed["account"]["overage"], "none");
    }
    change_kept(&second_home, |kept| {
        kept[GIVEN] = json!(kept[GIVEN].as_i64().unwrap() - 600_000)
    });

    let log = core.root.join("ownership-hooks.jsonl");
    let command = format!(
        "jq -c '{{hook_event_name,session_id,source,transcript_path:(.transcript_path // \"\" | split(\"/\") | last)}}' >> '{}'",
        log.display()
    );
    let hook = json!([{"hooks":[{"type":"command","command":command}]}]);
    let settings = json!({
        "permissions":{"allow":[format!("Bash({WAIT})")]},
        "hooks":{"SessionStart":hook,"SessionEnd":hook,"PreCompact":hook,"UserPromptSubmit":hook}
    });
    for word in [before, target] {
        service.treat(
            word,
            Manner {
                opens_wait: true,
                ..Manner::default()
            },
        );
    }
    let project = team(&mut core, "ownership", &[&first, &second], &settings);
    core.read("account.project.set", json!({
        "project_id":project, "auto_move":false,
        "allowed":[{"account_id":first,"spend_cap":null},{"account_id":second,"spend_cap":null}],
    }));
    let tab = start(&mut core, &project, &first, "worker");
    let first_tab = wait("initial synthetic turn ended", || rests(&mut core, &tab, 1));
    let session = first_tab["agent"]["session"]["id"].as_str().unwrap();
    let source = session_file(&first_home, session).expect("the source has a persisted transcript");
    let source_shape = transcript_shape(&source, before, None).expect("the source is readable");
    assert!(source_shape["matching_owner_rows"].as_u64().unwrap() > 0);
    observation(
        case,
        "source",
        json!({"at_limit_case":at_limit,"role":runtime(&first_tab),
               "records":source_shape,"hooks":hooks(&log)}),
    );
    wait("source wait is open", || {
        (waits(&first_home) == 1).then_some(())
    });
    if at_limit {
        service.uses_up_window(before);
        capture.screen(&mut core, &tab, "01-before-source-input");
        capture.send(&mut core, &tab, "01-source-text", "Go on");
        wait("the prompt shows its input", || {
            capture
                .screen(&mut core, &tab, "02-before-source-enter")
                .contains("Go on")
                .then_some(())
        });
        capture.send(&mut core, &tab, "02-source-enter", "\r");
        wait("the same source role is at its usage limit", || {
            capture.screen(&mut core, &tab, "03-source-at-limit");
            let listed = core.tab(&tab);
            (listed["agent"]["state"] == "at_limit"
                && listed["agent"]["limit"]["kind"] == "usage_limit")
                .then_some(())
        });
    }

    capture.screen(&mut core, &tab, "03-before-manual-relaunch");
    let listed = core.tab(&tab);
    assert_eq!(listed["generation"], 1);
    assert_eq!(listed["accounts"][0]["account_id"], first);
    assert_eq!(
        listed["agent"]["state"],
        if at_limit {
            "at_limit"
        } else {
            "waiting_input"
        }
    );
    assert_eq!(listed["agent"]["session"]["id"], session);
    // The session form sends this shape when a person selects another account, keeps the
    // conversation and chooses to switch now. It sends no prompt or go_on.
    let args = json!({
        "role_id":listed["agent"]["role_id"], "expect_generation":listed["generation"],
        "session":"resume", "account_id":second, "model":null, "effort":null, "wait_ms":0,
    });
    observation(
        case,
        "relaunch-request",
        json!({
            "op":"agent.relaunch","args":args,"source":runtime(&listed)
        }),
    );
    let mut pending = Some(core.begin_write("agent.relaunch", args));
    let moved = wait("the manual relaunch started its target", || {
        capture.screen(&mut core, &tab, "03-wait-for-target");
        finished_relaunch(case, &mut pending);
        let listed = core.tab(&tab);
        (listed["generation"] == 2 && listed["accounts"][0]["account_id"] == second)
            .then_some(listed)
    });
    let pinned_resume = format!("--resume\0{session}\0");
    let target_home = format!("CLAUDE_CONFIG_DIR={}\0", second_home.display());
    let (has_text_arg, telemetry_disabled) = wait("the target resumed the source id", || {
        capture.screen(&mut core, &tab, "03-target-process");
        finished_relaunch(case, &mut pending);
        let pid = *processes(&pinned_resume, &target_home).first()?;
        let argv = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let env = fs::read(format!("/proc/{pid}/environ")).ok()?;
        let has_text_arg = argv.split(|&byte| byte == 0).any(|arg| arg == b"--");
        let telemetry_disabled = env
            .split(|&byte| byte == 0)
            .any(|v| v == b"DISABLE_TELEMETRY=1");
        Some((has_text_arg, telemetry_disabled))
    });
    observation(
        case,
        "target-started",
        json!({"role":runtime(&moved),"hooks":hooks(&log),
               "old_id_in_resume":true,"target_config_dir_matches":true,
               "continuation_argument":has_text_arg,"telemetry_disabled":telemetry_disabled}),
    );
    assert!(
        !has_text_arg,
        "the manual resume passes no continuation text"
    );
    let dialog_deadline = Instant::now() + Duration::from_secs(30);
    let screen = wait(
        "the ownership title or the end of the observation window",
        || {
            let screen = capture.screen(&mut core, &tab, "04-before-ownership-choice");
            finished_relaunch(case, &mut pending);
            let seen = screen.lines().any(|line| line.trim() == MISMATCH);
            (seen || Instant::now() >= dialog_deadline).then_some(screen)
        },
    );
    let seen = screen.lines().any(|line| line.trim() == MISMATCH);
    let focus = dialog_focus(&screen, target, false);
    let state = core.tab(&tab);
    observation(
        case,
        "before-choice",
        json!({"dialog_seen":seen,"whole_dialog_matched":focus.is_some(),"modal_lines":menu(&screen),
               "role":runtime(&state),"hooks":hooks(&log),
               "original_id_still_verified":state["agent"]["session"]["id"] == session
                   && state["agent"]["session"]["verification"] == "verified",
               "source_prompt_reached_target":!service.turns(target, "Go on").is_empty()}),
    );
    assert!(seen, "no ownership title in the full capture for {case}");
    let carried =
        session_file(&second_home, session).expect("the target can see the original transcript");
    let original = fs::read(&carried).unwrap();
    assert!(
        focus.is_some(),
        "capture stopped at an unfamiliar ownership dialog"
    );
    key_at_dialog(&capture, &mut core, &tab, target, false, 2);
    let confirm = wait("the full copy confirmation", || {
        let screen = capture.screen(&mut core, &tab, "06-copy-confirmation");
        dialog_focus(&screen, target, true)
    });
    observation(
        case,
        "copy-confirmation",
        json!({"focused_option":confirm,"modal_lines":menu(&core.screen(&tab)),"hooks":hooks(&log)}),
    );
    key_at_dialog(&capture, &mut core, &tab, target, true, 0);
    let mut observed_files = std::collections::BTreeMap::new();
    let (new_id, shape) = wait("a new file that relates the copy to the original", || {
        capture.screen(&mut core, &tab, "07-after-copy");
        fs::read_dir(carried.parent()?)
            .ok()?
            .filter_map(Result::ok)
            .find_map(|entry| {
                let path = entry.path();
                let id = path.file_stem()?.to_str()?.to_owned();
                if path.extension()?.to_str()? != "jsonl" || id == session {
                    return None;
                }
                let shape = transcript_shape(&path, target, Some(session))?;
                let related = shape["matching_owner_rows"].as_u64()? > 0
                    && shape["branch_rows"].as_u64()? > 0
                    && shape["fork_rows"].as_u64()? > 0
                    && shape["linked_message_rows"].as_u64()? > 0;
                if observed_files.get(&id) != Some(&shape) {
                    observation(case, "new-file", json!({"new_id":id,"shape":shape}));
                    observed_files.insert(id.clone(), shape.clone());
                }
                related.then_some((id, shape))
            })
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let state = loop {
        capture.screen(&mut core, &tab, "07-after-copy");
        finished_relaunch(case, &mut pending);
        let state = core.tab(&tab);
        if state["agent"]["session"]["id"] == new_id
            || state["agent"]["session"]["verification"] == "unverified"
            || Instant::now() >= deadline
        {
            break state;
        }
        thread::sleep(Duration::from_millis(200));
    };
    observation(
        case,
        "after-copy",
        json!({
            "old_id":session,"new_id":new_id,"original_retained":fs::read(&carried).is_ok_and(|now| now == original),
            "source_retained":source.is_file(),"copy_shape":shape,
            "role":runtime(&state),"hooks":hooks(&log),
        }),
    );
}

#[test]
#[ignore = "needs the isolated official Claude Code recording job"]
fn idle_role_resumes_on_the_selected_account() {
    record("idle-relaunch", false);
}

#[test]
#[ignore = "needs the isolated official Claude Code recording job"]
fn limited_role_resumes_on_the_selected_account() {
    record("limited-relaunch", true);
}
