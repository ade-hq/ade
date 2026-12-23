use serde_json::json;

use super::*;

const SPACED: &str = r"C:\Program Files\ade\ade-core.exe";
const PLAIN: &str = r"C:\Users\runner\AppData\Local\ade\ade-core.exe";
const TAIL_TEXT: &str = "--ade-hook claude_statusline";

fn command(text: &str, way: Way) -> StatusLine {
    StatusLine::Command {
        command: format!("{text} {TAIL_TEXT}"),
        way,
    }
}

fn bare() -> Facts {
    Facts {
        bare_name: Some("ade-hook.exe".into()),
        short_path: None,
    }
}

#[test]
fn linux_and_macos_keep_the_quoted_path() {
    for os in [HostOs::Linux, HostOs::Macos] {
        // Whatever the facts say: they are Windows facts.
        for facts in [Facts::default(), bare()] {
            assert_eq!(
                status_line(os, "/opt/ade/ade-core", &facts),
                command("'/opt/ade/ade-core'", Way::Quoted)
            );
            assert_eq!(
                status_line(os, "/home/user/o'neil/ade core/ade-core", &facts),
                command("'/home/user/o'\\''neil/ade core/ade-core'", Way::Quoted)
            );
        }
        assert_eq!(
            first_choice(os, "/opt/ade/ade-core"),
            format!("'/opt/ade/ade-core' {TAIL_TEXT}")
        );
    }
}

#[test]
fn windows_takes_the_forward_slash_path_first_when_it_is_plain() {
    // Even when every other way is there: the forward-slash path comes first.
    let facts = Facts {
        short_path: Some(r"C:\Users\runner\AppData\Local\ade\ade-core.exe".into()),
        ..bare()
    };
    for facts in [Facts::default(), bare(), facts] {
        assert_eq!(
            status_line(HostOs::Windows, PLAIN, &facts),
            command(
                "C:/Users/runner/AppData/Local/ade/ade-core.exe",
                Way::ForwardSlashes
            )
        );
    }
    assert_eq!(
        first_choice(HostOs::Windows, PLAIN),
        format!("C:/Users/runner/AppData/Local/ade/ade-core.exe {TAIL_TEXT}")
    );
}

#[test]
fn a_path_with_a_space_takes_the_short_path_before_the_bare_name() {
    let facts = Facts {
        short_path: Some(r"C:\PROGRA~1\ade\ade-core.exe".into()),
        ..bare()
    };
    assert_eq!(
        status_line(HostOs::Windows, SPACED, &facts),
        command("C:/PROGRA~1/ade/ade-core.exe", Way::ShortPath)
    );
}

#[test]
fn a_short_path_that_is_not_plain_is_not_used_and_the_bare_name_comes_next() {
    let facts = Facts {
        short_path: Some(r"C:\Users\a&b\ade-core.exe".into()),
        ..bare()
    };
    assert_eq!(
        status_line(HostOs::Windows, SPACED, &facts),
        command("ade-hook.exe", Way::BareName)
    );
}

#[test]
fn a_path_with_a_space_and_no_short_path_takes_the_bare_name() {
    assert_eq!(
        status_line(HostOs::Windows, SPACED, &bare()),
        command("ade-hook.exe", Way::BareName)
    );
    // The provisional command written before the launch looked at anything: not plain, so quoted.
    assert_eq!(
        first_choice(HostOs::Windows, SPACED),
        format!("\"{SPACED}\" {TAIL_TEXT}")
    );
}

#[test]
fn the_owner_keeps_the_status_line_only_when_no_name_works() {
    // No short names on the volume: the call answers with the long path, which `gather` drops, so
    // no fact is left; and no launcher could be named either.
    for facts in [
        Facts::default(),
        Facts {
            short_path: Some(SPACED.into()),
            bare_name: None,
        },
    ] {
        assert_eq!(
            status_line(HostOs::Windows, SPACED, &facts),
            StatusLine::OwnerKept
        );
    }
}

#[test]
fn a_path_a_shell_reads_is_not_plain() {
    for path in [
        r"C:\Users\a&b\ade-core.exe",
        r"C:\Users\a(1)\ade-core.exe",
        r"C:\Users\a$b\ade-core.exe",
        r"C:\Users\a%b%\ade-core.exe",
        r"C:\Users\a'b\ade-core.exe",
        r"C:\Users\Ада\ade-core.exe",
        "",
    ] {
        assert!(!plain(&forward(path)), "{path}");
        assert_eq!(
            status_line(HostOs::Windows, path, &Facts::default()),
            StatusLine::OwnerKept,
            "{path}"
        );
    }
    assert!(plain("C:/Users/runner~1/ade-core.exe"));
    assert!(plain("//server/share/ade-core.exe"));
}

#[test]
fn a_bare_name_that_is_not_plain_is_not_used() {
    let facts = Facts {
        bare_name: Some("ade hook.exe".into()),
        short_path: None,
    };
    assert_eq!(
        status_line(HostOs::Windows, SPACED, &facts),
        StatusLine::OwnerKept
    );
}

#[test]
fn the_choice_keeps_the_owners_padding_and_refresh_interval() {
    let mut settings = json!({
        "hooks": {},
        "statusLine": {"type": "command", "command": "provisional", "padding": 2, "refreshInterval": 7},
    });
    apply(
        &mut settings,
        command("C:/a/ade-core.exe", Way::ForwardSlashes),
    );
    assert_eq!(
        settings["statusLine"],
        json!({
            "type": "command",
            "command": format!("C:/a/ade-core.exe {TAIL_TEXT}"),
            "padding": 2,
            "refreshInterval": 7,
        })
    );
}

#[test]
fn keeping_the_owners_line_leaves_no_status_line_and_every_hook() {
    let mut settings = json!({
        "hooks": {"Stop": [{"hooks": []}]},
        "statusLine": {"type": "command", "command": "provisional", "padding": 2},
    });
    apply(&mut settings, StatusLine::OwnerKept);
    assert_eq!(settings, json!({"hooks": {"Stop": [{"hooks": []}]}}));
}

#[test]
fn a_choice_never_adds_a_status_line_that_was_not_written() {
    let mut settings = json!({"hooks": {}});
    apply(&mut settings, command("ade-hook.exe", Way::BareName));
    assert_eq!(settings, json!({"hooks": {}}));
}

#[test]
fn a_short_path_counts_only_when_it_is_another_spelling_of_the_same_file() {
    let scratch = tempfile::tempdir().unwrap();
    let long = scratch.path().join("ade-core");
    let other = scratch.path().join("another-core");
    std::fs::write(&long, b"core").unwrap();
    std::fs::write(&other, b"core").unwrap();
    // Another spelling of the same file (`sub/..` stands in for a short name): used.
    std::fs::create_dir(scratch.path().join("sub")).unwrap();
    let spelled = scratch.path().join("sub").join("..").join("ade-core");
    assert_eq!(
        verified_short_path(&long, Some(spelled.clone())),
        spelled.to_str().map(str::to_owned)
    );
    // The long path again (a volume with no short names), however it is spelled: no short path.
    let again = long.to_str().unwrap().replace('/', "\\");
    assert_eq!(verified_short_path(&long, Some(long.clone())), None);
    assert_eq!(verified_short_path(&long, Some(again.into())), None);
    assert_eq!(
        verified_short_path(&long, Some(long.to_str().unwrap().to_uppercase().into())),
        None
    );
    // A different file, or one that is not there, or no answer: no short path.
    assert_eq!(verified_short_path(&long, Some(other)), None);
    assert_eq!(
        verified_short_path(&long, Some(scratch.path().join("missing"))),
        None
    );
    assert_eq!(verified_short_path(&long, None), None);
}

#[test]
fn the_programs_a_reader_accepts_are_the_ways_the_selector_can_write() {
    let programs = status_line_programs(PLAIN);
    assert_eq!(
        programs,
        [
            "C:/Users/runner/AppData/Local/ade/ade-core.exe",
            "ade-hook.exe"
        ]
    );
    // A path with a space has no plain spelling of its own: only the bare name remains. The path
    // is under a folder the test owns and does not exist, so no machine has a short name for it
    // (an installation of ADE under `Program Files` would).
    let scratch = tempfile::tempdir().unwrap();
    let spaced = scratch
        .path()
        .join("a folder with a space")
        .join("ade-core.exe");
    assert_eq!(
        status_line_programs(spaced.to_str().unwrap()),
        ["ade-hook.exe"]
    );
}

#[test]
fn every_choice_has_its_own_trace_stage() {
    let stages = [
        command("x", Way::Quoted).stage(),
        command("x", Way::BareName).stage(),
        command("x", Way::ForwardSlashes).stage(),
        command("x", Way::ShortPath).stage(),
        StatusLine::OwnerKept.stage(),
    ];
    let mut unique = stages.to_vec();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), stages.len());
}

#[test]
fn the_hook_launcher_is_made_once_and_named_for_the_host() {
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("data");
    let core = scratch.path().join("ade-core-binary");
    std::fs::write(&core, b"core").unwrap();
    let name = ensure_hook_launcher(&data, &core).unwrap();
    assert_eq!(name, ade_memory::launcher::exe_file_name(HOOK_LAUNCHER));
    let launcher = data.join("bin").join(&name);
    assert!(launcher.is_file());
    assert_eq!(std::fs::read(&launcher).unwrap(), b"core");
    // A second launch finds it there and still names it.
    assert_eq!(ensure_hook_launcher(&data, &core).unwrap(), name);
}

#[test]
fn only_the_owners_line_says_the_limit_has_no_reading() {
    for way in [
        Way::Quoted,
        Way::ForwardSlashes,
        Way::ShortPath,
        Way::BareName,
    ] {
        assert_eq!(command("x", way).note(), None);
    }
    assert_eq!(
        StatusLine::OwnerKept.note(),
        Some(AdapterNote::StatuslineUnavailable)
    );
}

/// The choice is made after the launch was stored, or prepared for a handover. In both the note
/// has to be in the stored binding, which is what the role's tab is read from.
#[test]
fn the_note_reaches_the_stored_binding_of_a_launch_and_of_a_handover() {
    use crate::{
        agents::claude::{LaunchAccount, LaunchRequest},
        store::{Change, GenerationRecord, GenerationState, Store, TerminalRecord, UnitKind},
        wire::{
            accounts::{AccountKind, ResolvedBy},
            common::Size,
            terminals::{Shell, State, Survivors},
        },
    };

    const TERMINAL: &str = "01a254bc-f780-7006-8006-5eed00000006";
    for handover in [false, true] {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let (platform, _) =
            ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(&root)).unwrap();
        let cwd = platform.paths.canonicalize(&root).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        store
            .apply(&[
                Change::PutTerminal(&TerminalRecord {
                    id: TERMINAL.into(),
                    project_id: None,
                    worktree_id: None,
                    cwd: cwd.as_str().into(),
                    cwd_canonical: cwd.clone(),
                    shell: Shell {
                        program: "claude".into(),
                        args: vec![],
                    },
                    env_names: vec![],
                    title_user: None,
                    size: Size { cols: 80, rows: 24 },
                    state: State::Running,
                    generation: 1,
                    position: 1,
                    created_at: 0,
                    updated_at: 0,
                    closed_at: None,
                }),
                Change::PutGeneration(&GenerationRecord {
                    terminal_id: TERMINAL.into(),
                    n: 1,
                    op_id: None,
                    state: GenerationState::Running,
                    boot: platform.processes.boot_id(),
                    process: None,
                    tree: None,
                    unit_kind: UnitKind::Session,
                    cwd_canonical: cwd,
                    core_instance: "01a254bc-f780-7000-8000-5eed00000000".into(),
                    started_at: 0,
                    ended_at: None,
                    end_reason: None,
                    exit_status: None,
                    forced: None,
                    final_seq: None,
                    survivors: Survivors::None,
                }),
            ])
            .unwrap();
        let home = platform.paths.home();
        let mut plan = LaunchPlan::build(
            LaunchRequest {
                terminal_id: TERMINAL,
                role_id: "01a254bc-f780-7009-8009-5eed00000009",
                generation: 1,
                cwd: &root,
                owner_home: home,
                account: &LaunchAccount {
                    account_id: "01a254bc-f780-7004-8004-5eed00000004".into(),
                    resolved_by: ResolvedBy::Explicit,
                    kind: AccountKind::Subscription,
                    program: root.join("claude"),
                    home: Some(home.to_owned()),
                    client_version: Some("2.1.345".into()),
                },
                resume: None,
                model: None,
                effort: None,
                prompt: None,
                title: "Agent",
                forwarder: &root.join("ade-core"),
                generation_dir: &root.join("generation"),
            },
            Environment::new(),
            0,
        )
        .unwrap();
        let mut prepared = store.prepare_claude_launch(TERMINAL, &plan).unwrap();
        if !handover {
            store.apply(&[Change::PutClaudeLaunch(&prepared)]).unwrap();
        }

        let note = plan.settle_status_line(StatusLine::OwnerKept).unwrap();
        assert!(plan.settings.as_ref().unwrap().get("statusLine").is_none());
        if handover {
            prepared.add_note(note).unwrap();
            store.apply(&[Change::PutClaudeLaunch(&prepared)]).unwrap();
        } else {
            store.add_launch_note(TERMINAL, 1, note).unwrap();
        }

        let stored = store.claude_generation(TERMINAL, 1).unwrap().unwrap();
        assert_eq!(stored.binding.notes, plan.generation.binding.notes);
        assert_eq!(
            stored.binding.notes,
            [
                AdapterNote::HooksPending,
                AdapterNote::SessionPending,
                AdapterNote::StatuslineUnavailable,
            ]
        );
    }
}
