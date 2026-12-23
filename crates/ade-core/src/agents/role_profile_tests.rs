use std::fs;

use serde_json::json;

use super::*;
use crate::agents::introduction::tests::{CLIENTS, Folder, args, version};

const LANGUAGES: [(AnswerLanguage, &str); 2] = [
    (AnswerLanguage::Ru, "Russian"),
    (AnswerLanguage::En, "English"),
];
const RULE: &str = "agy-workspace/.agents/plugins/ade/rules/AGENTS.md";

/// What one launch says about the language, wherever its client reads it.
fn languages(plan: &LaunchPlan) -> Vec<String> {
    let settings = plan.settings.iter().flat_map(|settings| {
        [
            &settings["language"],
            &settings["general"]["outputLanguage"],
        ]
        .into_iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect::<Vec<_>>()
    });
    let args = args(plan)
        .into_iter()
        .filter(|arg| arg.starts_with("developer_instructions="));
    let rules = plan.texts.iter().map(|(path, text)| {
        assert_eq!(path.to_str().unwrap().replace('\\', "/"), RULE);
        text.clone()
    });
    settings.chain(args).chain(rules).collect()
}

/// A start, a start with the person's first message and a resume.
#[test]
fn each_client_gets_the_language_its_own_way() {
    let folder = Folder::new();
    for client in CLIENTS {
        for (language, name) in LANGUAGES {
            for (resume, prompt) in [(false, None), (false, Some("first message")), (true, None)] {
                let mut plan = folder.plan(client, version(client), resume, prompt);
                assert_eq!(languages(&plan), Vec::<String>::new(), "{client:?}");
                let before = args(&plan);
                assert!(plan.answer_in(language, &folder.root), "{client:?}");

                let expected = match client {
                    AccountClient::Codex => {
                        format!("developer_instructions=\"Answer the user in {name}.\"")
                    }
                    AccountClient::Antigravity => format!("Always answer in {name}.\n"),
                    _ => name.to_owned(),
                };
                assert_eq!(languages(&plan), [expected], "{client:?} {resume}");

                // Only Codex takes it as an argument, and the launch keeps its own.
                let after = args(&plan);
                let added = if client == AccountClient::Codex { 2 } else { 0 };
                assert_eq!(after[added..], before[..], "{client:?}");
                let recorded = plan.recorded["args"].as_array().unwrap();
                assert_eq!(recorded.len(), after.len(), "{client:?}");
                assert!(!plan.recorded.to_string().contains(name), "{client:?}");
                if client == AccountClient::Codex {
                    assert_eq!(
                        recorded[..2],
                        [
                            json!("-c"),
                            json!("developer_instructions=<answer_language>")
                        ]
                    );
                }
            }
        }
    }
}

/// Codex reads one value of the key, so the person's, the language and the introduction share it.
#[test]
fn codex_gets_one_value_with_the_persons_instructions_first() {
    let folder = Folder::new();
    folder.codex_config("developer_instructions = \"Be brief\"\n");
    let mut plan = folder.plan(AccountClient::Codex, "codex-cli 0.178.0", false, None);
    assert!(plan.answer_in(AnswerLanguage::Ru, &folder.root));
    plan.introduce("You are the only agent", &folder.root)
        .unwrap();

    let values = languages(&plan);
    let [value] = values.as_slice() else {
        panic!("one value: {values:?}");
    };
    let table: toml::Table = value.parse().unwrap();
    assert_eq!(
        table["developer_instructions"].as_str(),
        Some("Be brief\n\nAnswer the user in Russian.\n\nYou are the only agent")
    );
    assert_eq!(
        plan.recorded["args"][1],
        "developer_instructions=<answer_language><introduction>"
    );
    assert_eq!(
        plan.recorded["args"].as_array().unwrap().len(),
        plan.spec.args.len()
    );
}

#[test]
fn codex_starts_without_the_language_when_the_persons_config_cannot_be_read() {
    let folder = Folder::new();
    for config in [
        "developer_instructions = \"open\nx",
        "developer_instructions = 5\n",
    ] {
        folder.codex_config(config);
        let mut plan = folder.plan(AccountClient::Codex, "codex-cli 0.178.0", false, None);
        let (before, recorded) = (args(&plan), plan.recorded.clone());
        assert!(
            !plan.answer_in(AnswerLanguage::Ru, &folder.root),
            "{config}"
        );
        assert_eq!(args(&plan), before, "{config}");
        assert_eq!(plan.recorded, recorded, "{config}");
    }
}

#[test]
fn qwen_keeps_the_language_the_person_set() {
    let folder = Folder::new();
    fs::create_dir(folder.root.join(".qwen")).unwrap();
    for (own, asked) in [
        (json!({"general": {"outputLanguage": "German"}}), false),
        (json!({"general": {"vimMode": true}}), true),
    ] {
        fs::write(folder.root.join(".qwen/settings.json"), own.to_string()).unwrap();
        let mut plan = folder.plan(AccountClient::QwenCode, "0.29.9", false, None);
        assert_eq!(plan.answer_in(AnswerLanguage::Ru, &folder.root), asked);
        assert_eq!(
            languages(&plan),
            if asked { vec!["Russian"] } else { vec![] },
            "{own}"
        );
    }
}

/// On a version ADE does not support these two get no file of ADE's.
#[test]
fn an_old_version_starts_without_the_language() {
    let folder = Folder::new();
    for client in [AccountClient::QwenCode, AccountClient::Antigravity] {
        let mut plan = folder.plan(client, "0.1.0", false, None);
        assert!(!plan.answer_in(AnswerLanguage::En, &folder.root));
        assert_eq!(languages(&plan), Vec::<String>::new(), "{client:?}");
    }
}

#[test]
fn the_language_rule_is_a_generated_file() {
    let (path, _) = antigravity::language_rule("Russian");
    assert!(antigravity::generated_files().contains(&path));
    assert!(antigravity::generated_dirs().contains(&path.parent().unwrap().to_path_buf()));
}

/// What full access adds to a client's command line, and the entry of the settings ADE writes.
fn full_access(client: AccountClient) -> (&'static [&'static str], Option<&'static str>) {
    match client {
        AccountClient::ClaudeCode => (
            &["--permission-mode", "bypassPermissions"],
            Some("skipDangerousModePermissionPrompt"),
        ),
        AccountClient::Codex => (
            &[
                "-c",
                "approval_policy=\"never\"",
                "-c",
                "sandbox_mode=\"danger-full-access\"",
            ],
            None,
        ),
        AccountClient::QwenCode => (&["--approval-mode", "yolo"], None),
        _ => (
            &["--dangerously-skip-permissions"],
            Some("allowNonWorkspaceAccess"),
        ),
    }
}

/// A start, a start with the person's first message and a resume.
#[test]
fn full_access_adds_each_clients_own_arguments_and_nothing_else() {
    let folder = Folder::new();
    for client in CLIENTS {
        let (flags, entry) = full_access(client);
        for (resume, prompt) in [(false, None), (false, Some("first message")), (true, None)] {
            let mut plan = folder.plan(client, version(client), resume, prompt);
            let (before, mut settings) = (args(&plan), plan.settings.clone());
            assert!(!before.iter().any(|arg| arg == flags[flags.len() - 1]));
            plan.allow_everything();

            let mut after = args(&plan);
            assert_eq!(plan.recorded["args"].as_array().unwrap().len(), after.len());
            let at = after.iter().position(|arg| arg == flags[0]).unwrap();
            // Before a Codex subcommand, and before the separator that starts Claude's prompt.
            for word in ["resume", "--"] {
                let word = after.iter().position(|arg| arg == word);
                assert!(word.is_none_or(|word| at < word), "{after:?}");
            }
            assert_eq!(plan.recorded["args"][at], flags[0], "{client:?}");
            let added: Vec<_> = after.drain(at..at + flags.len()).collect();
            assert_eq!(added, flags, "{client:?} {resume}");
            assert_eq!(after, before, "{client:?} {resume}");

            if let Some(entry) = entry {
                settings.as_mut().expect("ADE's settings file")[entry] = json!(true);
            }
            assert_eq!(plan.settings, settings, "{client:?} {resume}");
        }
    }
}

/// On a version ADE does not support there is no settings file, and the flag still goes.
#[test]
fn an_old_version_gets_the_flag_of_full_access_alone() {
    let folder = Folder::new();
    for client in [
        AccountClient::ClaudeCode,
        AccountClient::QwenCode,
        AccountClient::Antigravity,
    ] {
        let mut plan = folder.plan(client, "0.1.0", false, None);
        plan.allow_everything();
        assert_eq!(plan.settings, None, "{client:?}");
        let args = args(&plan);
        for flag in full_access(client).0 {
            assert!(args.iter().any(|arg| arg == flag), "{client:?} {args:?}");
        }
    }
}

/// Event: a person's or a project's Claude Code settings forbid the mode, so the client would
/// start with prompts nobody answers.
#[test]
fn claude_settings_that_forbid_the_mode_refuse_full_access() {
    let folder = Folder::new();
    let (home, cwd) = (folder.root.join("home"), folder.root.join("work"));
    for dir in [&home, &cwd.join(".claude")] {
        fs::create_dir_all(dir).unwrap();
    }
    let env = Environment::new();
    let check = |client, permission| check_permission(client, permission, &home, &cwd, &env);
    let claude = AccountClient::ClaudeCode;
    for path in [
        home.join("settings.json"),
        cwd.join(".claude/settings.json"),
        cwd.join(".claude/settings.local.json"),
    ] {
        let write = |value: &str| {
            let text = json!({"permissions": {"disableBypassPermissionsMode": value}});
            fs::write(&path, text.to_string()).unwrap();
        };
        write("other");
        assert!(check(claude, RolePermission::Full).is_ok(), "{path:?}");
        write("disable");
        let refused = check(claude, RolePermission::Full).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Unsupported);
        assert_eq!(
            Value::from(refused.details),
            json!({"what": "permission_profile_blocked", "client": "claude_code"}),
            "{path:?}"
        );
        assert!(check(claude, RolePermission::Default).is_ok());
        assert!(check(AccountClient::Codex, RolePermission::Full).is_ok());
        fs::remove_file(&path).unwrap();
    }
    assert!(check(claude, RolePermission::Full).is_ok());
}
