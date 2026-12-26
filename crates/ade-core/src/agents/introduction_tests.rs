use std::{fs, path::PathBuf};

use ade_platform::Environment;

use super::*;
use crate::{
    claude::{LaunchAccount, LaunchRequest},
    handover,
    store::HandoverSide,
    wire::{
        accounts::{AccountKind, ResolvedBy},
        agents::{AdapterSession, AdapterVerification},
    },
};

const TEXT: &str =
    "Ты единственный агент \"проекта\".\n\n- `ade context`: 100% %PATH%\r\n-- C:\\dir\\";
const SESSION: &str = "01a254bc-f780-7006-8006-5eed00000006";
pub(in crate::agents) const CLIENTS: [AccountClient; 4] = [
    AccountClient::ClaudeCode,
    AccountClient::Codex,
    AccountClient::QwenCode,
    AccountClient::Antigravity,
];
const RULE: &str = "agy-workspace/.agents/plugins/ade/rules/introduction.md";

pub(in crate::agents) struct Folder {
    _dir: tempfile::TempDir,
    pub(in crate::agents) root: PathBuf,
}

impl Folder {
    pub(in crate::agents) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("codex")).unwrap();
        Self { _dir: dir, root }
    }

    pub(in crate::agents) fn codex_config(&self, text: &str) {
        fs::write(self.root.join("codex/config.toml"), text).unwrap();
    }

    pub(in crate::agents) fn plan(
        &self,
        client: AccountClient,
        version: &str,
        resume: bool,
        prompt: Option<&str>,
    ) -> LaunchPlan {
        let account = LaunchAccount {
            account_id: "account".into(),
            resolved_by: ResolvedBy::Explicit,
            kind: AccountKind::Subscription,
            program: self.root.join(client.program()),
            home: (client == AccountClient::Codex).then(|| self.root.join("codex")),
            client_version: Some(version.into()),
        };
        let session = AdapterSession {
            client,
            id: Some(SESSION.into()),
            bound_by: None,
            verification: AdapterVerification::Verified,
            resumable: true,
            bound_at: None,
        };
        let mut env = Environment::new();
        env.set("HOME", &self.root);
        client
            .definition()
            .adapter
            .launch(
                LaunchRequest {
                    terminal_id: "terminal",
                    role_id: "role",
                    generation: 1,
                    cwd: &self.root,
                    owner_home: &self.root,
                    account: &account,
                    resume: resume.then_some(&session),
                    model: None,
                    effort: None,
                    prompt,
                    title: "Agent",
                    forwarder: &self.root.join("ade-core"),
                    generation_dir: &self.root.join("generation"),
                },
                env,
                0,
            )
            .unwrap()
    }
}

pub(in crate::agents) fn version(client: AccountClient) -> &'static str {
    match client {
        AccountClient::ClaudeCode => "2.1.345",
        AccountClient::Codex => "codex-cli 0.178.0",
        AccountClient::QwenCode => "0.29.9",
        _ => "1.5.32",
    }
}

pub(in crate::agents) fn args(plan: &LaunchPlan) -> Vec<String> {
    plan.spec
        .args
        .iter()
        .map(|arg| arg.to_str().unwrap().to_owned())
        .collect()
}

/// Every place of the launch that holds an introduction, as the client reads it.
fn introductions(plan: &LaunchPlan) -> Vec<String> {
    let args = args(plan);
    let options = args.iter().enumerate().filter_map(|(at, arg)| {
        if arg == "--append-system-prompt" {
            return Some(args[at + 1].clone());
        }
        if let Some(text) = arg.strip_prefix("--append-system-prompt=") {
            return Some(text.to_owned());
        }
        let value = arg.strip_prefix("developer_instructions=")?;
        assert_eq!(args[at - 1], "-c");
        let table: toml::Table = format!("value = {value}").parse().unwrap();
        Some(table["value"].as_str().unwrap().to_owned())
    });
    let rules = plan.texts.iter().map(|(path, text)| {
        assert_eq!(path.to_str().unwrap().replace('\\', "/"), RULE);
        let (head, body) = text.split_once("\n---\n\n").unwrap();
        assert!(head.starts_with("---\ntrigger: always_on\n"), "{head}");
        body.strip_suffix('\n').unwrap().to_owned()
    });
    options.chain(rules).collect()
}

/// A start, a start with the person's first message, a resume and a handover's new session.
#[test]
fn each_client_gets_the_text_once_at_every_launch() {
    let folder = Folder::new();
    let from = HandoverSide {
        local: None,
        client: AccountClient::ClaudeCode,
        model: None,
        effort: None,
        account_id: None,
        session_id: None,
    };
    let handover = handover::first_prompt("Agent", &from, uuid::Uuid::nil(), false);
    for client in CLIENTS {
        for (resume, prompt) in [
            (false, None),
            (false, Some("the first message")),
            (true, None),
            (false, Some(handover.as_str())),
        ] {
            let mut plan = folder.plan(client, version(client), resume, prompt);
            let before = args(&plan);
            assert_eq!(introductions(&plan), Vec::<String>::new());
            assert_eq!(
                plan.introduce(TEXT, &folder.root).unwrap(),
                Introduced::Passed
            );
            assert_eq!(introductions(&plan), [TEXT], "{client:?} {resume}");

            // No turn of its own: the launch has the prompt it had, in the place it had.
            assert_eq!(plan.generation.prompt_passed(), prompt.is_some());
            let after = args(&plan);
            if let Some(prompt) = prompt {
                assert_eq!(after.last(), before.last());
                assert!(after.last().unwrap().ends_with(prompt));
            }
            let kept: Vec<_> = after.iter().filter(|arg| before.contains(arg)).collect();
            assert!(kept.len() >= before.len(), "{client:?}: {after:?}");

            // The record has a place for each argument and never the text.
            let recorded = plan.recorded.to_string();
            assert!(!recorded.contains("единственный"), "{recorded}");
            assert_eq!(
                plan.recorded["args"].as_array().unwrap().len(),
                after.len(),
                "{client:?}"
            );
            assert_eq!(
                recorded.matches("<introduction>").count(),
                usize::from(client != AccountClient::Antigravity)
            );
        }
    }
}

#[test]
fn an_empty_text_changes_nothing() {
    let folder = Folder::new();
    for client in CLIENTS {
        for text in ["", " \n\t"] {
            let mut plan = folder.plan(client, version(client), false, None);
            let (args_before, recorded) = (args(&plan), plan.recorded.clone());
            assert_eq!(
                plan.introduce(text, &folder.root).unwrap(),
                Introduced::Empty
            );
            assert_eq!(args(&plan), args_before);
            assert_eq!(plan.recorded, recorded);
            assert!(plan.texts.is_empty());
        }
    }
    let mut plan = folder.plan(AccountClient::ClaudeCode, "2.1.345", false, None);
    assert!(plan.introduce("a\0b", &folder.root).is_err());
}

#[test]
fn codex_keeps_the_persons_own_instructions() {
    let folder = Folder::new();
    let launch = || {
        let mut plan = folder.plan(AccountClient::Codex, "codex-cli 0.178.0", false, None);
        let outcome = plan.introduce(TEXT, &folder.root).unwrap();
        (outcome, introductions(&plan), plan.recorded.to_string())
    };

    folder.codex_config(
        "model = \"m\"\ndeveloper_instructions = \"\"\"\nОтвечай \"кратко\".\nAlways.\"\"\"\n",
    );
    let (outcome, texts, recorded) = launch();
    assert_eq!(outcome, Introduced::Passed);
    assert_eq!(texts, [format!("Отвечай \"кратко\".\nAlways.\n\n{TEXT}")]);
    // Theirs stays out of the record too.
    assert!(!recorded.contains("кратко"), "{recorded}");

    for config in ["", "model = \"m\"\n", "developer_instructions = \"\"\n"] {
        folder.codex_config(config);
        assert_eq!(launch().1, [TEXT], "{config}");
    }

    // Theirs cannot be told: the launch goes on with it and without ADE's.
    for config in [
        "developer_instructions = \"open\nx",
        "developer_instructions = 5\n",
    ] {
        folder.codex_config(config);
        let (outcome, texts, _) = launch();
        assert_eq!(outcome, Introduced::OwnerConfigUnreadable, "{config}");
        assert_eq!(texts, Vec::<String>::new(), "{config}");
    }
    let file = folder.root.join("codex/config.toml");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert_eq!(launch().0, Introduced::OwnerConfigUnreadable);
}

/// Codex without an account folder of its own reads `~/.codex`.
#[test]
fn codex_reads_the_default_home() {
    let folder = Folder::new();
    fs::create_dir(folder.root.join(".codex")).unwrap();
    fs::write(
        folder.root.join(".codex/config.toml"),
        "developer_instructions = \"Mine\"\n",
    )
    .unwrap();
    let mut plan = folder.plan(AccountClient::Codex, "codex-cli 0.178.0", false, None);
    plan.spec.env.remove("CODEX_HOME".as_ref());
    plan.introduce("Ours", &folder.root).unwrap();
    assert_eq!(introductions(&plan), ["Mine\n\nOurs"]);
}

/// An unknown option stops Qwen Code, and Antigravity gets no plugin, on a version ADE does not
/// support.
#[test]
fn an_old_version_starts_without_the_text() {
    let folder = Folder::new();
    for client in [AccountClient::QwenCode, AccountClient::Antigravity] {
        let mut plan = folder.plan(client, "0.1.0", false, None);
        assert_eq!(
            plan.introduce(TEXT, &folder.root).unwrap(),
            Introduced::Unsupported
        );
        assert_eq!(introductions(&plan), Vec::<String>::new());
    }
}

/// The longest text fits what Antigravity reads of one rule, and its file is cleaned up.
#[test]
fn the_rule_fits_its_client_and_is_a_generated_file() {
    let (path, text) = antigravity::introduction_rule(&"語".repeat(MAX_CHARS));
    assert!(text.len() < 24_000);
    assert!(antigravity::generated_files().contains(&path));
    assert!(antigravity::generated_dirs().contains(&path.parent().unwrap().to_path_buf()));
}
