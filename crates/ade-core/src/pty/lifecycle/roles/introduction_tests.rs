//! On Windows the introduction shares one command line with the first message and with the person's
//! own Codex instructions, and a launch that works without it must not fail because of it. The
//! line is built the same way on every system, so these cases run on Linux too.

use std::{ffi::OsStr, fs, path::PathBuf};

use ade_platform::{
    fake::{self, FakeConfig},
    portable::win_cmdline::{MAX_COMMAND_LINE, command_line},
};

use super::*;

const TEXT: &str = "Ты единственный агент \"проекта\".\nВторая строка";
const MESSAGE: &str = "Read \"this\" log:\n";

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    platform: Platform,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("codex")).unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(&root)).unwrap();
        Self {
            _dir: dir,
            root,
            platform,
        }
    }

    fn plan(&self, client: AccountClient, version: &str, prompt: Option<&str>) -> LaunchPlan {
        let account = LaunchAccount {
            account_id: "account".into(),
            resolved_by: ResolvedBy::Explicit,
            kind: AccountKind::Subscription,
            program: self.root.join(client.program()),
            home: (client == AccountClient::Codex).then(|| self.root.join("codex")),
            client_version: Some(version.into()),
        };
        let mut env = Environment::new();
        env.set("HOME", &self.root);
        let request = LaunchRequest {
            terminal_id: "terminal",
            role_id: "role",
            generation: 1,
            cwd: &self.root,
            owner_home: &self.root,
            account: &account,
            resume: None,
            model: None,
            effort: None,
            prompt,
            title: "Agent",
            forwarder: &self.root.join("ade-core"),
            generation_dir: &self.root.join("generation"),
        };
        client.definition().adapter.launch(request, env, 0).unwrap()
    }

    fn introduce(&self, host: HostOs, plan: &mut LaunchPlan) -> Option<&'static str> {
        introduce_on(host, &self.platform, plan, TEXT, &self.root).unwrap()
    }

    /// The outcome, and whether this very plan's arguments and record are still the same. Two
    /// plans never compare: Claude Code gets a random session id at each launch.
    fn unchanged(&self, host: HostOs, plan: &mut LaunchPlan) -> (Option<&'static str>, bool, bool) {
        let (args, recorded) = (plan.spec.args.clone(), plan.recorded.clone());
        let left_out = self.introduce(host, plan);
        (left_out, plan.spec.args == args, plan.recorded == recorded)
    }
}

/// The length of the line Windows gets.
fn line(plan: &LaunchPlan) -> usize {
    let units = |text: &OsStr| -> Vec<u16> { text.to_str().unwrap().encode_utf16().collect() };
    let args: Vec<_> = plan.spec.args.iter().map(|arg| units(arg)).collect();
    let args: Vec<_> = args.iter().map(Vec::as_slice).collect();
    command_line(&units(plan.spec.program.as_os_str()), &args, &[])
        .unwrap()
        .line
        .len()
}

#[test]
fn a_long_first_message_leaves_the_introduction_out_and_arrives_whole() {
    let fixture = Fixture::new();
    for (client, version) in [
        (AccountClient::ClaudeCode, "2.1.345"),
        (AccountClient::Codex, "codex-cli 0.178.0"),
        (AccountClient::QwenCode, "0.29.9"),
    ] {
        let mut short = fixture.plan(client, version, Some(MESSAGE));
        assert_eq!(fixture.introduce(HostOs::Windows, &mut short), None);
        let most = MAX_COMMAND_LINE - 1 - LATER_ARGS - line(&short);
        for (more, expected) in [
            (0, (None, false, false)),
            (1, (Some("introduction.too_long"), true, true)),
        ] {
            let message = format!("{MESSAGE}{}", "x".repeat(most + more));
            let mut plan = fixture.plan(client, version, Some(&message));
            assert_eq!(
                fixture.unchanged(HostOs::Windows, &mut plan),
                expected,
                "{client:?} {more}"
            );
            let last = plan.spec.args.last().unwrap().to_str().unwrap();
            assert!(last.ends_with(&message), "{client:?} {more}");

            // Only Windows has this limit.
            let mut elsewhere = fixture.plan(client, version, Some(&message));
            assert_eq!(
                fixture.unchanged(HostOs::Linux, &mut elsewhere),
                (None, false, false),
                "{client:?} {more}"
            );
        }
    }
}

#[test]
fn long_own_codex_instructions_leave_the_introduction_out() {
    let fixture = Fixture::new();
    let launch = |own: usize| {
        fs::write(
            fixture.root.join("codex/config.toml"),
            format!("developer_instructions = \"{}\"\n", "x".repeat(own)),
        )
        .unwrap();
        let mut plan = fixture.plan(AccountClient::Codex, "codex-cli 0.178.0", None);
        fixture.unchanged(HostOs::Windows, &mut plan)
    };
    assert_eq!(launch(1_000), (None, false, false));
    // Codex reads them from its file, as it does without an introduction.
    assert_eq!(
        launch(MAX_COMMAND_LINE),
        (Some("introduction.too_long"), true, true)
    );
}

/// Antigravity's text is in a file and takes nothing of the line.
#[test]
fn a_text_outside_the_line_stays() {
    let fixture = Fixture::new();
    let message = "x".repeat(MAX_COMMAND_LINE);
    let mut plan = fixture.plan(AccountClient::Antigravity, "1.5.28", Some(&message));
    assert_eq!(fixture.introduce(HostOs::Windows, &mut plan), None);
    assert_eq!(plan.texts.len(), 1);
}
