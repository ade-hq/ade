//! What a launch takes from the local settings file of the main checkout.

use std::{ffi::OsStr, fs, io, path::Path};

use ade_platform::{Environment, HostOs, host_os};

use super::{LaunchAccount, LaunchPlan, LaunchRequest};
use crate::wire::{
    accounts::{AccountKind, ResolvedBy},
    agents::{AccountClient, AdapterNote, AdapterSession, AdapterVerification},
};

const LOCAL: &str = ".claude/settings.local.json";
const HOOKS_OFF: &str = r#"{"disableAllHooks":true}"#;

/// A launch in `task`, a linked worktree of the repository in `main`, with a local settings file in
/// each of them.
fn launch(root: &Path, main: &str, task: &str, resume: bool) -> io::Result<LaunchPlan> {
    let admin = root.join("main/.git/worktrees/task");
    for (path, text) in [
        (root.join("main/.git/HEAD"), "ref: refs/heads/main\n"),
        (admin.join("commondir"), "../..\n"),
        (
            root.join("task/.git"),
            &*format!("gitdir: {}\n", admin.display()),
        ),
        (root.join("main").join(LOCAL), main),
        (root.join("task").join(LOCAL), task),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let account = LaunchAccount {
        account_id: "account".into(),
        resolved_by: ResolvedBy::Explicit,
        kind: AccountKind::Subscription,
        program: root.join("claude"),
        home: Some(root.join("home")),
        client_version: Some("2.1.341".into()),
    };
    let session = AdapterSession {
        client: AccountClient::ClaudeCode,
        id: Some("7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a".into()),
        bound_by: None,
        verification: AdapterVerification::Verified,
        resumable: true,
        bound_at: None,
    };
    let request = LaunchRequest {
        terminal_id: "terminal",
        role_id: "role",
        generation: 1,
        cwd: &root.join("task"),
        owner_home: root,
        account: &account,
        resume: resume.then_some(&session),
        model: None,
        effort: None,
        prompt: None,
        title: "Agent",
        forwarder: &root.join("ade-core"),
        generation_dir: &root.join("generation"),
    };
    let mut env = Environment::new();
    env.set("HOME", root);
    LaunchPlan::build_for(request, env, 1_797_000_000_000, None)
}

/// Event: a person switches hooks off in Claude Code, or gives it a status line, in the main
/// checkout, and a role works in a linked worktree of it.
#[test]
fn hooks_and_the_status_line_follow_the_main_checkout_in_a_linked_worktree() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    // On Windows Claude Code keeps the file in the starting folder.
    let read = host_os() != HostOs::Windows;
    let off = |plan: &LaunchPlan| {
        let notes = &plan.generation.binding.notes;
        let off = notes.contains(&AdapterNote::HooksDisabled);
        assert_eq!(off, plan.settings.is_none(), "{notes:?}");
        off
    };

    // Claude Code runs no hook then, so the role says so and has no session to go on with.
    assert_eq!(off(&launch(&root, HOOKS_OFF, "{}", false).unwrap()), read);
    let resumed = launch(&root, HOOKS_OFF, "{}", true);
    let refused = resumed.is_err_and(|cause| cause.kind() == io::ErrorKind::Unsupported);
    assert_eq!(refused, read);

    // The main checkout's value stands over the one in the worktree.
    let on = launch(&root, r#"{"disableAllHooks":false}"#, HOOKS_OFF, false).unwrap();
    assert_eq!(off(&on), !read);

    let line = r#"{"statusLine":{"type":"command","command":"my-line"}}"#;
    let plan = launch(&root, line, "{}", false).unwrap();
    let chained = plan.spec.env.get(OsStr::new("ADE_CHAIN_STATUSLINE"));
    assert_eq!(chained, read.then_some(OsStr::new("my-line")));
}
