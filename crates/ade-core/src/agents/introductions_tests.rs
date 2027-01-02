use std::{collections::HashSet, fs, path::Path};

use regex::Regex;

use super::{ENGLISH, PREVIOUS_ENGLISH, RUSSIAN, Texts};
use crate::{
    agents::{continuation, role_profile::Audience},
    homes::hashing::sha256_hex,
    notifications::Language,
    wire::{
        agents::{AnswerLanguage, RecoveryCause},
        control::ControlSet,
    },
};

// Exact snapshots of Cyrillic lines in legacy readers, owner notices,
// display data and existing comments. A new Cyrillic source line is reported
// even if its file already has an exception.
const EXCEPTIONS: &[(&str, &str)] = &[
    (
        "accounts/home_binding.rs",
        "4fc4604a38311ed3c8e2ca9ff228f5e5bce0d98f1bfd62049739addbd093837a",
    ),
    (
        "accounts/import/plan.rs",
        "6a0c1fe5c3911185d36137f05bfeeebd5e7a959b41b4f1449f36fcf4c7423499",
    ),
    (
        "agents/continuation.rs",
        "129e8b61417d76e88ff51f851da01102da2bab2a8ac82db16281fe3a64fb2985",
    ),
    (
        "agents/mcp.rs",
        "105ce40b66621e6e39953c69947a8d4063f24104e5d091fc3689e39522cb8be6",
    ),
    (
        "agents/open_wait.rs",
        "ddca9a1002dabfa33618314ac94bcc388be68c64740455de7d511c2319371268",
    ),
    (
        "agents/turn_end.rs",
        "89206f045755a8cd495e7de8bca3b81e3beee4899847569553d9546789960882",
    ),
    (
        "projects/sandbox.rs",
        "d24ebd093a697bf2562bdd37365bbfa955f7098c226fd256963fe8e16b47f648",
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
        "11092bb6034c423597e1fc1aeba05c5da9d261cbcc2f4eefe02b59757cd60981",
    ),
    (
        "wire/accounts.rs",
        "ed14217f791d7d3f65c398dcb7ab8d0695174567d73975021e5b2f37827e4bf8",
    ),
];

#[test]
fn built_in_text_reaching_agents_has_no_cyrillic() {
    let cyrillic = Regex::new(r"\p{Cyrillic}").unwrap();
    let package = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = package.join("src");
    let ui = package.join("../../ui/src");
    let mut violations = Vec::new();
    for path in [
        "accounts",
        "ade_mcp",
        "agents",
        "agents.rs",
        "bin",
        "cli",
        "control",
        "dialogue",
        "handover",
        "ipc",
        "project_run.rs",
        "projects",
        "pty",
        "strictness",
        "supervisor",
        "tasks",
        "wire",
    ] {
        scan(&core, &core.join(path), &cyrillic, &mut violations);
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
    let documents = crate::supervisor::settings::DocumentLanguage::default().instructions(None);
    let russian = Audience::for_launch(ControlSet::Pm, false, None, Language::Russian);
    assert_eq!(russian.language, AnswerLanguage::Ru);
    assert!(
        russian
            .instructions(&documents)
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
            .instructions(&documents)
            .contains("Use English if that file gives no clear language for this work.")
    );
    for audience in [russian, worker] {
        assert!(!cyrillic.is_match(&audience.instructions(&documents)));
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

#[test]
fn the_previous_english_inventory_only_maps_former_team_defaults() {
    let kinds: Vec<_> = PREVIOUS_ENGLISH.keys().map(String::as_str).collect();
    assert_eq!(kinds, ["lead", "pm"]);

    let current: HashSet<_> = ENGLISH
        .values()
        .map(|lines| sha256_hex(lines.join("\n").as_bytes()))
        .collect();
    let stored: Texts = serde_json::from_str(include_str!(
        "../ipc/control/tests/account_plan/previous_team_introductions.json"
    ))
    .unwrap();

    let mut seen = HashSet::new();
    for (kind, hashes) in PREVIOUS_ENGLISH.iter() {
        assert!(!hashes.is_empty(), "{kind} has no previous English default");
        for hash in hashes {
            assert_eq!(hash.len(), 64, "{kind} has an invalid hash");
            assert!(
                hash.bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
                "{kind} has an invalid hash"
            );
            assert!(seen.insert(hash), "{kind} repeats a previous default");
            assert!(!current.contains(hash), "{kind} matches a current default");
        }

        let previous = stored[kind].join("\n");
        assert!(hashes.contains(&sha256_hex(previous.as_bytes())));
        assert_eq!(super::team(&previous), ENGLISH[kind].join("\n"));
        assert_eq!(super::single(&previous), previous);
        let edited = format!("{previous}\n");
        assert_eq!(super::team(&edited), edited);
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
    // A comment-looking prefix can be part of a multiline agent message.
    let lines: Vec<_> = source
        .lines()
        .map(str::trim)
        .enumerate()
        .filter(|(_, line)| cyrillic.is_match(line))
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
