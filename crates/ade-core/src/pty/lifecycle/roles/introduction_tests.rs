//! On Windows the introduction shares one command line with the first message and with the person's
//! own Codex instructions, and a launch that works without it must not fail because of it. The
//! line is built the same way on every system, so these cases run on Linux too. The language of the
//! role shares Codex's value with it.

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
            home: matches!(client, AccountClient::Codex | AccountClient::OpenCode2)
                .then(|| self.root.join("codex")),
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
    let mut plan = fixture.plan(AccountClient::Antigravity, "1.5.32", Some(&message));
    assert_eq!(fixture.introduce(HostOs::Windows, &mut plan), None);
    assert_eq!(plan.texts.len(), 1);
}

fn ask(fixture: &Fixture, host: HostOs, plan: &mut LaunchPlan) -> bool {
    use crate::wire::agents::{AdapterNote, AnswerLanguage};

    let profile = RoleProfile {
        answer_language: Some(AnswerLanguage::Ru),
        ..RoleProfile::default()
    };
    apply_profile(host, &fixture.platform, plan, profile, &fixture.root);
    // What was asked for is shown either way, and the note says when it was not passed.
    let binding = &plan.generation.binding;
    assert_eq!(binding.profile, Some(profile));
    !binding.notes.contains(&AdapterNote::LanguageNotApplied)
}

#[test]
fn long_own_codex_instructions_leave_the_language_out() {
    let fixture = Fixture::new();
    for (own, host, asked) in [
        (1_000, HostOs::Windows, true),
        (MAX_COMMAND_LINE, HostOs::Windows, false),
        (MAX_COMMAND_LINE, HostOs::Linux, true),
    ] {
        fs::write(
            fixture.root.join("codex/config.toml"),
            format!("developer_instructions = \"{}\"\n", "x".repeat(own)),
        )
        .unwrap();
        let mut plan = fixture.plan(AccountClient::Codex, "codex-cli 0.178.0", None);
        let before = plan.spec.args.clone();
        assert_eq!(ask(&fixture, host, &mut plan), asked, "{host:?} {own}");
        assert_eq!(plan.spec.args == before, !asked, "{host:?} {own}");
    }
}

/// npm's Codex is a command file that ADE starts with Node, so its arguments never reach `cmd.exe`.
#[test]
fn an_npm_codex_gets_the_language_and_a_lone_command_file_does_not_on_windows() {
    use crate::clients::start::tests::{NODE_LINE, Prefix};

    if ade_platform::host_os() != HostOs::Windows {
        ade_platform::fixture_fs::left_out("the test checks native Windows behavior");
        return;
    }
    let fixture = Fixture::new();
    let prefix = Prefix::new();
    let (npm, _) = prefix.install("npm", AccountClient::Codex, "bin/codex.js", NODE_LINE);
    prefix.file("npm/node.exe", "MZ");
    let alone = prefix.launcher("pnpm", AccountClient::Codex);
    for (program, asked) in [(npm, true), (alone, false)] {
        let mut plan = fixture.plan(AccountClient::Codex, "codex-cli 0.178.0", None);
        plan.spec.program = program;
        let before = plan.spec.args.clone();
        assert_eq!(ask(&fixture, HostOs::Windows, &mut plan), asked);
        assert_eq!(plan.spec.args == before, !asked);
    }
}

/// Event: Codex installed with pnpm, whose command file has no npm package beside it.
#[test]
fn full_access_refuses_a_lone_codex_command_file_on_windows() {
    use crate::{
        clients::start::tests::{NODE_LINE, Prefix},
        wire::agents::RolePermission,
    };

    let fixture = Fixture::new();
    let prefix = Prefix::new();
    let (npm, _) = prefix.install("npm", AccountClient::Codex, "bin/codex.js", NODE_LINE);
    prefix.file("npm/node.exe", "MZ");
    let alone = prefix.launcher("pnpm", AccountClient::Codex);
    let windows = ade_platform::host_os() == HostOs::Windows;
    for (program, permission, refused) in [
        (&npm, RolePermission::Full, false),
        (&alone, RolePermission::Default, false),
        (&alone, RolePermission::Full, windows),
    ] {
        let mut plan = fixture.plan(AccountClient::Codex, "codex-cli 0.178.0", None);
        plan.spec.program.clone_from(program);
        let profile = RoleProfile {
            permission,
            ..RoleProfile::default()
        };
        apply_profile(
            HostOs::Windows,
            &fixture.platform,
            &mut plan,
            profile,
            &fixture.root,
        );
        let checked = refuse_command_file(&fixture.platform, &plan, profile);
        assert_eq!(checked.is_err(), refused, "{program:?} {permission:?}");
        if let Err(cause) = checked {
            assert_eq!(cause.details["what"], "permission_profile_launcher");
        }
    }
}

/// An introduction that does not fit takes back only itself.
#[test]
fn a_long_introduction_leaves_the_language_in() {
    let fixture = Fixture::new();
    let mut plan = fixture.plan(AccountClient::Codex, "codex-cli 0.178.0", None);
    assert!(ask(&fixture, HostOs::Windows, &mut plan));
    let (args, recorded) = (plan.spec.args.clone(), plan.recorded.clone());
    let long = "x".repeat(MAX_COMMAND_LINE);
    let left_out = introduce_on(
        HostOs::Windows,
        &fixture.platform,
        &mut plan,
        &long,
        &fixture.root,
    )
    .unwrap();
    assert_eq!(left_out, Some("introduction.too_long"));
    assert_eq!(plan.spec.args, args);
    assert_eq!(plan.recorded, recorded);
}

/// A role that moved to OpenCode with a language answers in it where OpenCode starts. Elsewhere the
/// launch is left as it was and says so.
#[test]
fn opencode_takes_the_saved_language_only_where_it_starts() {
    let fixture = Fixture::new();
    let mut plan = fixture.plan(AccountClient::OpenCode2, "2.4.1", None);
    let (args, settings) = (plan.spec.args.clone(), plan.settings.clone());
    let starts = AccountClient::OpenCode2.definition().launch_available;
    assert_eq!(ask(&fixture, HostOs::Linux, &mut plan), starts);
    assert_eq!(plan.spec.args, args);
    assert_eq!(plan.settings != settings, starts);
    assert_eq!(plan.texts.len(), usize::from(starts));
}

/// The text can hold a key. The error, the record of the launch and what a log line could print of
/// either name the variable and never its value.
#[test]
fn a_refusal_for_opencode_settings_in_the_environment_never_shows_them() {
    let fixture = Fixture::new();
    let mut plan = fixture.plan(AccountClient::OpenCode2, "2.4.1", None);
    let own = r#"{"provider": {"made-up": {"apiKey": "made-up-value""#;
    plan.spec.env.set("OPENCODE_CONFIG_CONTENT", own);
    let refusal = crate::agents::opencode::server::settle(&mut plan, None).unwrap_err();
    let traced = format!("{refusal:?} {:?} {}", plan.spec, plan.recorded);
    let failure = opencode_refused(refusal);
    assert_eq!(failure.details["what"], "opencode_content_unreadable");
    let error = serde_json::to_string(&failure).unwrap();
    assert!(error.contains("OPENCODE_CONFIG_CONTENT"), "{error}");
    for shown in [error, format!("{failure:?}"), traced] {
        for part in ["made-up", "apiKey"] {
            assert!(!shown.contains(part), "{shown}");
        }
    }
}

#[test]
fn a_windows_line_that_fits_the_working_rules_leaves_out_the_longer_team_text() {
    use crate::wire::control::ControlSet;

    let fixture = Fixture::new();
    let launch = |prompt: &str| fixture.plan(AccountClient::ClaudeCode, "2.1.345", Some(prompt));
    let mut short = launch(MESSAGE);
    assert_eq!(fixture.introduce(HostOs::Windows, &mut short), None);
    let space = MAX_COMMAND_LINE - 1 - LATER_ARGS - line(&short);
    let message = format!("{MESSAGE}{}", "x".repeat(space));
    let mut before = launch(&message);
    assert_eq!(fixture.introduce(HostOs::Windows, &mut before), None);

    let rules = crate::agents::introductions::rules(ControlSet::Pm, None).unwrap();
    let mut after = launch(&message);
    let args = after.spec.args.clone();
    let recorded = after.recorded.clone();
    let text = format!("{TEXT}\n\n{rules}");
    assert_eq!(
        introduce_on(
            HostOs::Windows,
            &fixture.platform,
            &mut after,
            &text,
            &fixture.root
        )
        .unwrap(),
        Some("introduction.too_long")
    );
    assert_eq!(after.spec.args, args);
    assert_eq!(after.recorded, recorded);
}
