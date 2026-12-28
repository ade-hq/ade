//! Hosted recording through the real core. Only synthetic identity and session metadata is saved.

use std::io::Write;

use super::*;

const BEFORE: &str = "ownership-before";
const BEFORE_OTHER_ORG: &str = "ownership-before-other-org";
const BEFORE_PRINT: &str = "ownership-before-print";
const AFTER: &str = "ownership-after";
const LEGACY: &str = "ownership-legacy";
const OTHER_ORG: &str = "ownership-other-org";
const BEFORE_LOGIN: &str = "before@example.invalid";
const AFTER_LOGIN: &str = "after@example.invalid";
const AFTER_ACCOUNT: &str = "00000000-0000-4000-8000-000000000003";
const AFTER_ORG: &str = "00000000-0000-4000-8000-000000000004";
const MISMATCH: &str = "This session belongs to another account";
const DISCLOSURE: &str = "Continuing this conversation in a new account shares its history, including the files that Claude read, with that account.";

pub(super) fn identity(word: &str) -> (&'static str, &'static str, &'static str) {
    match word {
        BEFORE | BEFORE_OTHER_ORG | BEFORE_PRINT => (ACCOUNT, ORGANIZATION, BEFORE_LOGIN),
        AFTER | LEGACY => (AFTER_ACCOUNT, AFTER_ORG, AFTER_LOGIN),
        OTHER_ORG => (ACCOUNT, AFTER_ORG, BEFORE_LOGIN),
        _ => (ACCOUNT, ORGANIZATION, "owner@example.invalid"),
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

fn transcript_shape(file: &Path, target: &str) -> Value {
    let data = fs::read_to_string(file).unwrap();
    let (account, organization, _) = identity(target);
    let rows: Vec<Value> = data
        .lines()
        .map(|line| serde_json::from_str(line).expect("synthetic transcript JSONL"))
        .collect();
    let mut types = std::collections::BTreeMap::new();
    let mut owners = 0;
    let mut matching_owners = 0;
    for row in &rows {
        if let Some(kind) = row["type"].as_str() {
            *types.entry(kind).or_insert(0) += 1;
            if kind == "session-owner" {
                owners += 1;
                if row["accountUuid"] == account && row["organizationUuid"] == organization {
                    matching_owners += 1;
                }
            }
        }
    }
    json!({"row_types":types,"owner_rows":owners,"matching_owner_rows":matching_owners})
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

fn record(target: &str) {
    let service = stand_in();
    let mut core = core();
    let capture = Capture::new(target);
    let before = if target == OTHER_ORG {
        BEFORE_OTHER_ORG
    } else {
        BEFORE
    };
    let (first, first_home) = account(&mut core, before);
    let (second, second_home) = account(&mut core, target);
    let (before_account, before_org, _) = identity(before);
    let (after_account, after_org, _) = identity(target);
    assert_ne!(before_org, after_org);
    assert_eq!(before_account == after_account, target == OTHER_ORG);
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
        "hooks":{"SessionStart":hook,"SessionEnd":hook,"PreCompact":hook}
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
    let tab = start(&mut core, &project, &first, "worker");
    let first_tab = wait("initial synthetic turn ended", || rests(&mut core, &tab, 1));
    let session = first_tab["agent"]["session"]["id"].as_str().unwrap();
    let source = session_file(&first_home, session).expect("the source has a persisted transcript");
    observation(
        target,
        "source",
        json!({"role":runtime(&first_tab),"records":transcript_shape(&source, before),"hooks":hooks(&log)}),
    );
    wait("source wait is open", || {
        (waits(&first_home) == 1).then_some(())
    });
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

    let moved = wait("the real automatic move launched its target", || {
        capture.screen(&mut core, &tab, "03-wait-for-target");
        let listed = core.tab(&tab);
        (listed["generation"] == 2 && listed["accounts"][0]["account_id"] == second)
            .then_some(listed)
    });
    observation(
        target,
        "target-started",
        json!({"role": runtime(&moved), "hooks":hooks(&log)}),
    );
    let screen = wait("the ownership title or a completed turn", || {
        let screen = capture.screen(&mut core, &tab, "04-before-ownership-choice");
        let seen = screen.lines().any(|line| line.trim() == MISMATCH);
        (seen || rests(&mut core, &tab, 2).is_some() && !service.turns(target, "Go on").is_empty())
            .then_some(screen)
    });
    let seen = screen.lines().any(|line| line.trim() == MISMATCH);
    let focus = dialog_focus(&screen, target, false);
    let state = core.tab(&tab);
    observation(
        target,
        "before-choice",
        json!({"dialog_seen":seen,"whole_dialog_matched":focus.is_some(),"modal_lines":menu(&screen),"role":runtime(&state),"hooks":hooks(&log)}),
    );
    assert!(
        seen,
        "the two vendor sign-ins must reach the ownership dialog"
    );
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
        target,
        "copy-confirmation",
        json!({"focused_option":confirm,"modal_lines":menu(&core.screen(&tab)),"hooks":hooks(&log)}),
    );
    key_at_dialog(&capture, &mut core, &tab, target, true, 0);
    let (new_id, copy) = wait("a new file for the copied session", || {
        capture.screen(&mut core, &tab, "07-after-copy");
        fs::read_dir(carried.parent()?)
            .ok()?
            .filter_map(Result::ok)
            .find_map(|entry| {
                let path = entry.path();
                let id = path.file_stem()?.to_str()?.to_owned();
                (path.extension()?.to_str()? == "jsonl"
                    && id != session
                    && !fs::read(&path).ok()?.is_empty())
                .then_some((id, path))
            })
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let state = loop {
        capture.screen(&mut core, &tab, "07-after-copy");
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
        target,
        "after-copy",
        json!({
            "old_id":session,"new_id":new_id,"original_retained":fs::read(&carried).is_ok_and(|now| now == original),
            "source_retained":source.is_file(),"copy_shape":transcript_shape(&copy, target),
            "role":runtime(&state),"hooks":hooks(&log),
        }),
    );
}

#[test]
#[ignore = "needs the isolated official Claude Code recording job"]
fn different_account_and_organization() {
    record(AFTER);
}

#[test]
#[ignore = "needs the isolated official Claude Code recording job"]
fn same_account_different_organization() {
    record(OTHER_ORG);
}

/// The official CLI without the core's managed dialogue wrapper. Keep only envelope fields.
fn print_resume(root: &Path, cwd: &Path, home: &Path, case: &str, id: &str, stream: bool) {
    use std::process::Stdio;

    let stdout = root.join(format!("{case}.out"));
    let stderr = root.join(format!("{case}.err"));
    let mut command = Command::new(std::env::var_os("ADE_CLAUDE").unwrap());
    command
        .env_clear()
        .env("HOME", home)
        .env("CLAUDE_CONFIG_DIR", home)
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("DISABLE_TELEMETRY", "1")
        .current_dir(cwd)
        .args(["-p", "--resume", id, "--tools", ""])
        .stdout(fs::File::create(&stdout).unwrap())
        .stderr(fs::File::create(&stderr).unwrap());
    if stream {
        command
            .args([
                "--verbose",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
            ])
            .stdin(Stdio::piped());
    } else {
        command
            .args(["--output-format", "json", "Continue the synthetic task."])
            .stdin(Stdio::null());
    }
    let mut child = command.spawn().unwrap();
    if let Some(mut input) = child.stdin.take() {
        let prompt = json!({"type":"user","message":{"role":"user","content":"Continue the synthetic task."}});
        let _ = writeln!(input, "{prompt}");
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    let (exit, timed_out) = loop {
        if let Some(exit) = child.try_wait().unwrap() {
            break (exit.code(), false);
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            break (child.wait().unwrap().code(), true);
        }
        thread::sleep(Duration::from_millis(100));
    };
    let output = fs::read_to_string(stdout).unwrap_or_default();
    let errors = fs::read_to_string(stderr).unwrap_or_default();
    let envelopes: Vec<_> = output
        .lines()
        .filter_map(|line| {
            let frame: Value = serde_json::from_str(line).ok()?;
            Some(json!({
                "type":frame["type"],"subtype":frame["subtype"],
                "session_id":frame["session_id"], "is_error":frame["is_error"]
            }))
        })
        .collect();
    observation(
        case,
        "client-only",
        json!({
            "original_id":id, "exit":exit,"timed_out":timed_out,
            "ownership_notice":output.contains(MISMATCH) || errors.contains(MISMATCH),
            "stderr_present":!errors.is_empty(),"envelopes":envelopes
        }),
    );
}

#[test]
#[ignore = "needs the isolated official Claude Code recording job"]
fn print_and_stream_resume_across_owners() {
    let mut core = core();
    let (first, first_home) = account(&mut core, BEFORE_PRINT);
    let (second, second_home) = signs_in(&mut core, AFTER);
    let (_, legacy_home) = signs_in(&mut core, LEGACY);
    let project = team(&mut core, "print-ownership", &[&first, &second], &json!({}));
    let tab = start(&mut core, &project, &first, "worker");
    let tab = wait("headless probe's original turn", || {
        rests(&mut core, &tab, 1)
    });
    let id = tab["agent"]["session"]["id"].as_str().unwrap();
    let source = session_file(&first_home, id).expect("source transcript exists");
    let cwd = core.root.join(PROJECTS).join("print-ownership");
    let folder = |home: &Path| {
        let path = home
            .join("projects")
            .join(source.parent().unwrap().file_name().unwrap());
        fs::create_dir_all(&path).unwrap();
        path.join(source.file_name().unwrap())
    };
    let bytes = fs::read_to_string(&source).unwrap();
    let owner_rows = bytes
        .lines()
        .filter(|row| {
            serde_json::from_str::<Value>(row).is_ok_and(|row| row["type"] == "session-owner")
        })
        .count();
    observation(
        "print-original",
        "source",
        json!({"id":id,"owner_rows":owner_rows}),
    );
    assert!(
        owner_rows > 0,
        "the cross-owner control requires original owner rows"
    );
    let target = folder(&second_home);
    fs::write(&target, &bytes).unwrap();
    print_resume(
        &core.root,
        &cwd,
        &second_home,
        "print-cross-owner",
        id,
        false,
    );
    fs::write(&target, &bytes).unwrap();
    print_resume(
        &core.root,
        &cwd,
        &second_home,
        "stream-cross-owner",
        id,
        true,
    );
    let no_owner: String = bytes
        .lines()
        .filter(|row| {
            serde_json::from_str::<Value>(row).is_ok_and(|row| row["type"] != "session-owner")
        })
        .map(|line| format!("{line}\n"))
        .collect();
    fs::write(folder(&legacy_home), no_owner).unwrap();
    print_resume(
        &core.root,
        &cwd,
        &legacy_home,
        "print-without-owner-rows",
        id,
        false,
    );
}
