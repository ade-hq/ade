use std::{fs, path::Path};

use regex::Regex;

use super::{ENGLISH, RUSSIAN};
use crate::{
    agents::{continuation, role_profile::Audience},
    homes::hashing::sha256_hex,
    notifications::Language,
    wire::{
        agents::{AnswerLanguage, RecoveryCause},
        control::ControlSet,
    },
};

// Exact snapshots of the Cyrillic lines in legacy readers, owner notices and
// the sandbox's display data. Their paths follow the production code. New
// Cyrillic is reported even if the surrounding file already has an exception.
const EXCEPTIONS: &[(&str, &str)] = &[
    (
        "accounts/import/plan.rs",
        "6a0c1fe5c3911185d36137f05bfeeebd5e7a959b41b4f1449f36fcf4c7423499",
    ),
    (
        "agents/continuation.rs",
        "129e8b61417d76e88ff51f851da01102da2bab2a8ac82db16281fe3a64fb2985",
    ),
    (
        "agents/open_wait.rs",
        "ddca9a1002dabfa33618314ac94bcc388be68c64740455de7d511c2319371268",
    ),
    (
        "projects/sandbox.rs",
        "aba626722d997b6a2da7d26c08577b06d9d12c72a81aa3a38395196a3e3959cb",
    ),
    (
        "pty/lifecycle/worktree_sandbox.rs",
        "b7d20edd0b410bef262336eb91efeec2d667721312f8ce9c6b9172015300037a",
    ),
    (
        "pty/lifecycle.rs",
        "d57f02e400eee4b6dec02f6f1082dc6acd8b5216570c3f7c6d78f7606a5c5e4d",
    ),
    (
        "tasks/clock_claims.rs",
        "5f3167214682722a8920d2773879b6733bc96312c0008ab20742a989c9b5dac2",
    ),
];

#[test]
fn built_in_text_reaching_agents_has_no_cyrillic() {
    let cyrillic = Regex::new(r"\p{Cyrillic}").unwrap();
    let package = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = package.join("src");
    let ui = package.join("../../ui/src");
    let mut violations = Vec::new();
    for folder in [
        "accounts",
        "ade_mcp",
        "agents",
        "bin",
        "cli",
        "control",
        "handover",
        "ipc",
        "projects",
        "pty",
        "strictness",
        "supervisor",
        "tasks",
        "wire",
    ] {
        scan(&core, &core.join(folder), &cyrillic, &mut violations);
    }
    for file in [
        "i18n/introductions/en.json",
        "i18n/introductions/en.ts",
        "team/first-message.ts",
        "wizard/creation.ts",
    ] {
        scan(&ui, &ui.join(file), &cyrillic, &mut violations);
    }
    assert!(
        violations.is_empty(),
        "Cyrillic in ADE text sources: {violations:?}"
    );

    for text in ENGLISH.values() {
        assert!(!cyrillic.is_match(&text.join("\n")));
    }
    for cause in [
        RecoveryCause::Reset,
        RecoveryCause::Reboot,
        RecoveryCause::Crash,
    ] {
        let line = continuation::launch_line(cause);
        assert!(!cyrillic.is_match(&continuation::launch_with_wait(&line)));
    }
    let russian = Audience::for_launch(ControlSet::Pm, false, None, Language::Russian);
    assert_eq!(russian.language, AnswerLanguage::Ru);
    assert!(
        russian
            .instructions()
            .starts_with("Speak with the owner in Russian,")
    );
    let worker = Audience::for_launch(
        ControlSet::Worker,
        false,
        Some(AnswerLanguage::Ru),
        Language::Russian,
    );
    assert_eq!(worker.language, AnswerLanguage::En);
    assert!(
        worker
            .instructions()
            .contains("Write to other agents in English")
    );
    for audience in [russian, worker] {
        assert!(!cyrillic.is_match(&audience.instructions()));
    }
}

#[test]
fn the_legacy_inventory_maps_only_exact_stored_defaults() {
    let current = include_str!("../../../../ui/src/i18n/introductions/ru.ts");
    for (kind, historical) in RUSSIAN.iter() {
        assert!(ENGLISH.contains_key(kind), "{kind} has no English default");
        assert!(!historical.is_empty(), "{kind} has no Russian default");
        let start = format!("  {kind}: [\n");
        let array = current
            .split_once(&start)
            .unwrap()
            .1
            .split_once("  ].join(")
            .unwrap()
            .0;
        let russian = array
            .lines()
            .map(|line| serde_json::from_str::<String>(line.trim().trim_end_matches(',')).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        let resolve: fn(&str) -> std::borrow::Cow<'_, str> =
            if matches!(kind.as_str(), "agent" | "agentPlain") {
                super::single
            } else {
                super::team
            };
        assert_eq!(resolve(&russian), ENGLISH[kind].join("\n"));
        let edited = format!("{russian}\n");
        assert_eq!(resolve(&edited), edited);
    }
}

fn scan(root: &Path, path: &Path, cyrillic: &Regex, violations: &mut Vec<String>) {
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            if !matches!(entry.file_name().to_str(), Some("tests" | "test")) {
                scan(root, &entry.path(), cyrillic, violations);
            }
        }
        return;
    }
    let name = path.file_name().unwrap().to_str().unwrap();
    if name == "tests.rs" || name.ends_with("_tests.rs") {
        return;
    }
    if !matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("rs" | "ts" | "json")
    ) {
        return;
    }
    let relative = path
        .strip_prefix(root)
        .unwrap()
        .to_str()
        .unwrap()
        .replace('\\', "/");
    let text = fs::read_to_string(path).unwrap();
    // These modules put their unit tests after the production code.
    let source = if matches!(
        relative.as_str(),
        "agents/continuation.rs"
            | "pty/file.rs"
            | "pty/lifecycle/handovers.rs"
            | "tasks/clock_claims.rs"
            | "tasks/raised_text.rs"
    ) {
        text.split_once("\n#[cfg(test)]\nmod tests {\n")
            .map_or(text.as_str(), |(source, _)| source)
    } else {
        &text
    };
    let lines: Vec<_> = source
        .lines()
        .map(str::trim)
        .enumerate()
        .filter(|(_, line)| {
            !["//", "/*", "*"]
                .iter()
                .any(|prefix| line.starts_with(*prefix))
                && cyrillic.is_match(line)
        })
        .collect();
    if lines.is_empty() {
        return;
    }
    let body = lines
        .iter()
        .map(|(_, line)| *line)
        .collect::<Vec<_>>()
        .join("\n");
    let digest = sha256_hex(body.as_bytes());
    if !EXCEPTIONS
        .iter()
        .any(|(file, hash)| *file == relative && *hash == digest)
    {
        violations.extend(
            lines
                .iter()
                .map(|(line, _)| format!("{relative}:{}", line + 1)),
        );
    }
}
