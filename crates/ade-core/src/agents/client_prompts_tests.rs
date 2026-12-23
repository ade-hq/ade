use ade_platform::Environment;
use serde_json::json;

use super::*;
use crate::claude::{forbids_full_access, layers_in};

const CLAUDE: Option<&str> = Some("2.1.357");
const CODEX: Option<&str> = Some("0.180.0");
const QWEN: Option<&str> = Some("0.29.9");

/// A computer with one account's settings folder and one project folder. Nothing outside it is
/// read, except the machine's own policy folders of the systems that fix their paths.
struct Computer {
    _dir: tempfile::TempDir,
    root: PathBuf,
    env: Environment,
}

impl Computer {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for name in ["home", "work"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        let mut env = Environment::new();
        env.set("HOME", &root);
        for name in ["ProgramFiles", "ProgramData"] {
            env.set(name, root.join(name));
        }
        env.set("QWEN_CODE_SYSTEM_SETTINGS_PATH", root.join("system.json"));
        env.set("QWEN_CODE_SYSTEM_DEFAULTS_PATH", root.join("defaults.json"));
        Self {
            _dir: dir,
            root,
            env,
        }
    }

    fn with(files: &[(&str, &str)]) -> Self {
        let computer = Self::new();
        for (path, text) in files {
            computer.write(path, text);
        }
        computer
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn start<T>(
        &self,
        folder: &str,
        version: Option<&str>,
        managed: bool,
        read: impl FnOnce(&Start<'_>) -> T,
    ) -> T {
        read(&Start {
            home: &self.root.join("home"),
            cwd: &self.root.join(folder),
            env: &self.env,
            version: &|| version.map(str::to_owned),
            managed,
        })
    }

    fn says(&self, client: AccountClient, version: Option<&str>) -> ClientPrompts {
        self.start("work", version, false, |start| answer(client, start))
    }
}

fn mode(mode: &str) -> String {
    json!({"permissions": {"defaultMode": mode}}).to_string()
}

const HOME: &str = "home/settings.json";
const PROJECT: &str = "work/.claude/settings.json";
const LOCAL: &str = "work/.claude/settings.local.json";
const BAN: &str = r#"{"permissions":{"disableBypassPermissionsMode":"disable"}}"#;
const NO_AUTO: &str = r#"{"disableAutoMode":"disable"}"#;
const REFUSES: &str = r#"{"permissions":{"denyInsteadOfPrompting":true}}"#;

#[test]
fn claude_code_answers_by_its_strongest_settings_file() {
    let (bypass, auto, plan) = (&*mode("bypassPermissions"), &*mode("auto"), &*mode("plan"));
    let (deny, manual, edits) = (&*mode("dontAsk"), &*mode("manual"), &*mode("acceptEdits"));
    let ask = &*mode("default");
    for (files, expected) in [
        (&[][..], Reviews),
        (&[(HOME, "{}")], Reviews),
        (&[(HOME, ask)], Asks),
        (&[(HOME, manual)], Asks),
        (&[(HOME, edits)], Asks),
        (&[(HOME, plan)], Asks),
        (&[(HOME, auto)], Reviews),
        (&[(HOME, deny)], DoesNotAsk),
        (&[(HOME, bypass)], DoesNotAsk),
        // The nearer file wins, whichever way it points.
        (&[(HOME, bypass), (PROJECT, ask)], Asks),
        (&[(HOME, ask), (PROJECT, plan), (LOCAL, deny)], DoesNotAsk),
        // A project cannot give these two, and what applies instead is not documented.
        (&[(PROJECT, bypass)], Unknown),
        (&[(HOME, ask), (LOCAL, bypass)], Unknown),
        (&[(HOME, ask), (PROJECT, auto)], Unknown),
        // The mode is asked for and forbidden at once.
        (&[(HOME, bypass), (PROJECT, BAN)], Unknown),
        // Without the reviewing mode the client asks.
        (&[(HOME, NO_AUTO)], Asks),
        (&[(HOME, auto), (PROJECT, NO_AUTO)], Asks),
        (&[(HOME, bypass), (PROJECT, NO_AUTO)], DoesNotAsk),
        // It refuses instead of asking, and a project cannot set that.
        (&[(HOME, REFUSES)], DoesNotAsk),
        (&[(HOME, REFUSES), (PROJECT, ask)], DoesNotAsk),
        (&[(HOME, ask), (PROJECT, REFUSES)], Asks),
        // Values and policies that ADE does not know.
        (&[(HOME, &*mode("sometimes"))], Unknown),
        (&[(HOME, r#"{"permissions":{"defaultMode":1}}"#)], Unknown),
        (&[(HOME, r#"{"policyHelper":{"path":"/x"}}"#)], Unknown),
        (&[(HOME, ask), ("home/remote-settings.json", "{}")], Unknown),
    ] {
        let computer = Computer::with(files);
        let said = computer.says(AccountClient::ClaudeCode, CLAUDE);
        assert_eq!(said, expected, "{files:?}");
    }
}

#[test]
fn claude_code_with_nothing_set_answers_by_its_version() {
    let empty = Computer::new();
    let refuses = Computer::with(&[(HOME, REFUSES), (PROJECT, &mode("default"))]);
    for (computer, version, managed, expected) in [
        (&empty, Some("2.1.283"), false, Reviews),
        (&empty, Some("2.1.282"), false, Unknown),
        (&empty, None, false, Unknown),
        // Behind ADE's own dialogue it starts in the asking mode.
        (&empty, Some("2.1.302"), true, Asks),
        (&empty, Some("2.1.301"), true, Unknown),
        (&refuses, Some("2.1.319"), false, DoesNotAsk),
        (&refuses, Some("2.1.318"), false, Unknown),
    ] {
        let said = computer.start("work", version, managed, |start| {
            answer(AccountClient::ClaudeCode, start)
        });
        assert_eq!(said, expected, "{version:?} {managed}");
    }
}

#[test]
fn claude_code_follows_the_settings_of_the_whole_machine() {
    const BASE: &str = "machine/managed-settings.json";
    const FIRST: &str = "machine/managed-settings.d/10-first.json";
    const SECOND: &str = "machine/managed-settings.d/20-second.json";
    let (bypass, ask) = (&*mode("bypassPermissions"), &*mode("default"));
    for (files, expected) in [
        (&[(BASE, bypass), (LOCAL, ask), (HOME, ask)][..], DoesNotAsk),
        (&[(BASE, ask), (HOME, bypass)], Asks),
        // The later of two drop-ins counts, and both come over the base.
        (&[(BASE, ask), (FIRST, ask), (SECOND, bypass)], DoesNotAsk),
        (&[(BASE, bypass), (FIRST, bypass), (SECOND, ask)], Asks),
        (&[(BASE, BAN), (HOME, bypass)], Unknown),
        (&[(HOME, ask), (SECOND, "{")], Unknown),
        (&[(HOME, ask), (BASE, r#"{"policyHelper":{}}"#)], Unknown),
    ] {
        let computer = Computer::with(files);
        let said = computer.start("work", CLAUDE, false, |start| {
            layers_in(
                &computer.root.join("machine"),
                start.home,
                start.cwd,
                start.env,
            )
            .map_or(Unknown, |layers| claude_code(&layers, start))
        });
        assert_eq!(said, expected, "{files:?}");
    }
}

/// Event: a person forbids or chooses a mode in Claude Code once, in the main checkout, and a role
/// works in a linked worktree of it.
#[test]
fn the_local_file_of_the_main_checkout_counts_in_a_linked_worktree() {
    const MAIN: &str = "work/.claude/settings.local.json";
    let linked = |files: &[(&str, &str)]| {
        let computer = Computer::with(files);
        computer.write("work/.git/HEAD", "ref: refs/heads/main\n");
        computer.write("work/.git/worktrees/task/commondir", "../..\n");
        let own = computer.root.join("work/.git/worktrees/task");
        computer.write("task/.git", &format!("gitdir: {}\n", own.display()));
        computer
    };
    let banned = |computer: &Computer, folder: &str| {
        computer.start(folder, None, false, |start| {
            forbids_full_access(start.home, start.cwd, start.env)
        })
    };
    let said = |computer: &Computer| {
        computer.start("task", CLAUDE, false, |start| {
            answer(AccountClient::ClaudeCode, start)
        })
    };
    // On Windows Claude Code keeps the file in the starting folder.
    let read = host_os() != HostOs::Windows;

    let forbids = linked(&[(MAIN, BAN)]);
    assert!(banned(&forbids, "work"));
    assert_eq!(banned(&forbids, "task"), read);
    assert!(!banned(&linked(&[]), "task"));

    // It stands over the one that an older version left in the worktree.
    let asks = mode("default");
    let chooses = linked(&[
        (MAIN, &mode("dontAsk")),
        ("task/.claude/settings.local.json", &asks),
    ]);
    assert_eq!(said(&chooses), if read { DoesNotAsk } else { Asks });

    // A home folder kept in Git is no project of its own.
    let home = linked(&[(MAIN, BAN)]);
    let mut env = Environment::new();
    env.set("HOME", home.root.join("work"));
    env.set("ProgramFiles", home.root.join("ProgramFiles"));
    let (settings, cwd) = (home.root.join("home"), home.root.join("task"));
    assert!(!forbids_full_access(&settings, &cwd, &env));
}

const CONFIG: &str = "home/config.toml";
const PROJECT_CONFIG: &str = "work/.codex/config.toml";

#[test]
fn codex_answers_by_its_policy_sandbox_and_reviewer() {
    let user = "approvals_reviewer = 'user'\n";
    let read_only = "sandbox_mode = 'read-only'";
    for (files, expected) in [
        (&[][..], Reviews),
        (&[(CONFIG, "model = 'gpt-6.2-sol'")], Reviews),
        (&[(CONFIG, "sandbox_mode = 'workspace-write'")], Reviews),
        (&[(CONFIG, "approvals_reviewer = 'auto_review'")], Reviews),
        (&[(CONFIG, user)], Asks),
        (&[(CONFIG, read_only)], Asks),
        (&[(CONFIG, "approval_policy = 'never'")], DoesNotAsk),
        (
            &[(CONFIG, "sandbox_mode = 'danger-full-access'")],
            DoesNotAsk,
        ),
        (
            &[(CONFIG, "default_permissions = ':danger-full-access'")],
            DoesNotAsk,
        ),
        // Values it refuses, and ones whose meaning is in another place.
        (&[(CONFIG, "approval_policy = 'untrusted'")], Unknown),
        (
            &[(CONFIG, "approval_policy = { granular = { rules = true } }")],
            Unknown,
        ),
        (&[(CONFIG, "default_permissions = 'mine'")], Unknown),
        (
            &[(
                CONFIG,
                "sandbox_mode = 'read-only'\ndefault_permissions = ':workspace'",
            )],
            Unknown,
        ),
        (&[(CONFIG, "approvals_reviewer = 'colleague'")], Unknown),
        (
            &[(CONFIG, "approval_policy = 'never'\nprofile = 'work'")],
            Unknown,
        ),
        (&[(CONFIG, "model_provider = 'gateway'")], Unknown),
        (
            &[(CONFIG, "[features]\nguardian_approval = false")],
            Unknown,
        ),
        // The switch counts only where no reviewer is named.
        (
            &[(
                CONFIG,
                "approvals_reviewer = 'auto_review'\n[features]\nguardian_approval = false",
            )],
            Reviews,
        ),
        // A project's file counts only in a trusted folder.
        (
            &[
                (CONFIG, user),
                (PROJECT_CONFIG, "sandbox_mode = 'read-only'"),
            ],
            Unknown,
        ),
        (&[(CONFIG, user), (PROJECT_CONFIG, "model = 'x'")], Asks),
        // What the company's server sent.
        (
            &[(CONFIG, user), ("home/managed-config-1a2b.json", "{}")],
            Unknown,
        ),
        (
            &[
                (CONFIG, user),
                ("home/cloud-config-bundle-cache.json", "{}"),
            ],
            Unknown,
        ),
    ] {
        let computer = Computer::with(files);
        let said = computer.says(AccountClient::Codex, CODEX);
        assert_eq!(said, expected, "{files:?}");
    }

    let empty = Computer::new();
    assert_eq!(empty.says(AccountClient::Codex, Some("0.179.9")), Unknown);
    assert_eq!(empty.says(AccountClient::Codex, None), Unknown);

    // Windows keeps the settings of the whole machine where a case can write them.
    let policy = r"ProgramData/OpenAI/Codex/requirements.toml";
    let machine = Computer::with(&[(CONFIG, user), (policy, "")]);
    let expected = if host_os() == HostOs::Windows {
        Unknown
    } else {
        Asks
    };
    assert_eq!(machine.says(AccountClient::Codex, CODEX), expected);
}

#[test]
fn codex_has_a_stricter_policy_in_a_folder_marked_untrusted() {
    for (folder, trust, expected) in [
        ("work", "untrusted", Unknown),
        ("work", "trusted", Reviews),
        ("home", "untrusted", Reviews),
    ] {
        let computer = Computer::new();
        let folder = computer.root.join(folder);
        let key = toml::Value::String(folder.to_str().unwrap().into());
        computer.write(
            CONFIG,
            &format!("[projects.{key}]\ntrust_level = '{trust}'"),
        );
        let said = computer.says(AccountClient::Codex, CODEX);
        assert_eq!(said, expected, "{folder:?} {trust}");
    }
}

#[test]
fn qwen_code_answers_by_the_strongest_layer() {
    const USER: &str = "home/settings.json";
    const WORKSPACE: &str = "work/.qwen/settings.json";
    let mode = |mode: &str| json!({"tools": {"approvalMode": mode}}).to_string();
    let (yolo, ask, auto) = (&*mode("yolo"), &*mode("default"), &*mode("auto"));
    for (files, expected) in [
        (&[][..], Reviews),
        (&[(USER, auto)], Reviews),
        (&[(USER, ask)], Asks),
        (&[(USER, &*mode("plan"))], Asks),
        (&[(USER, &*mode("auto_edit"))], Asks),
        (&[(USER, &*mode(" YOLO "))], DoesNotAsk),
        (
            &[(USER, "// mine\n{\"tools\":{\"approvalMode\":\"yolo\"}}")],
            DoesNotAsk,
        ),
        (&[("defaults.json", yolo)], DoesNotAsk),
        (&[("defaults.json", yolo), (USER, ask)], Asks),
        (&[(USER, ask), (WORKSPACE, yolo)], DoesNotAsk),
        (&[(WORKSPACE, yolo), ("system.json", ask)], Asks),
        (&[(USER, &*mode("sometimes"))], Unknown),
        (&[(USER, r#"{"approvalMode":"yolo"}"#)], Unknown),
        (
            &[
                (USER, yolo),
                (
                    "system.json",
                    r#"{"security":{"folderTrust":{"enabled":true}}}"#,
                ),
            ],
            Unknown,
        ),
    ] {
        let computer = Computer::with(files);
        let said = computer.says(AccountClient::QwenCode, QWEN);
        assert_eq!(said, expected, "{files:?}");
    }
    let empty = Computer::new();
    assert_eq!(empty.says(AccountClient::QwenCode, None), Unknown);
}

#[test]
fn a_file_that_cannot_be_read_leaves_the_answer_open() {
    use AccountClient::{ClaudeCode, Codex, QwenCode};
    // A folder in the place of a file cannot be read on any system.
    let computer = Computer::new();
    fs::create_dir_all(computer.root.join("home/settings.json")).unwrap();
    fs::create_dir_all(computer.root.join("home/config.toml")).unwrap();
    for (client, version) in [(ClaudeCode, CLAUDE), (Codex, CODEX), (QwenCode, QWEN)] {
        assert_eq!(computer.says(client, version), Unknown, "{client:?}");
    }
    let ask = &*mode("default");
    let local = "work/.claude/settings.local.json";
    let qwen = r#"{"tools":{"approvalMode":"default"}}"#;
    for (client, version, whole, damaged, text) in [
        (ClaudeCode, CLAUDE, (LOCAL, ask), HOME, "{\"permissions\":"),
        (ClaudeCode, CLAUDE, (HOME, ask), PROJECT, "[]"),
        (ClaudeCode, CLAUDE, (HOME, ask), local, ""),
        (Codex, CODEX, (PROJECT_CONFIG, ""), CONFIG, "model = "),
        (Codex, CODEX, (CONFIG, ""), PROJECT_CONFIG, "model = "),
        (QwenCode, QWEN, ("system.json", qwen), HOME, "{"),
        (QwenCode, QWEN, (HOME, qwen), "defaults.json", "{"),
    ] {
        let computer = Computer::with(&[whole]);
        assert_ne!(computer.says(client, version), Unknown, "{client:?}");
        computer.write(damaged, text);
        let said = computer.says(client, version);
        assert_eq!(said, Unknown, "{client:?} {damaged}");
    }
}

#[test]
fn a_client_that_is_not_verified_at_the_source_has_no_answer() {
    let computer = Computer::with(&[(HOME, &mode("bypassPermissions"))]);
    for client in [AccountClient::Antigravity, AccountClient::OpenCode2] {
        assert_eq!(computer.says(client, Some("99.0.0")), Unknown, "{client:?}");
    }
}
