use std::{fs, path::PathBuf};

use ade_platform::Environment;
use serde_json::json;

use super::*;

const CODEX: &str = "0.180.0";

/// What a resume names for a person with this `config.toml`, when Codex answers `settings`.
fn named(config: &str, version: &str, settings: &Value) -> Option<Vec<String>> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for name in ["home", "work"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    let work = toml::Value::String(root.join("work").to_str().unwrap().into());
    let config = config.replace("WORK", &work.to_string());
    fs::write(root.join("home/config.toml"), config).unwrap();
    let mut env = Environment::new();
    for name in ["ProgramFiles", "ProgramData"] {
        env.set(name, root.join(name));
    }
    let home: PathBuf = root.join("home");
    let start = Start {
        home: &home,
        cwd: &root.join("work"),
        env: &env,
        version: &|| Some(version.to_owned()),
        managed: false,
    };
    resume_rights(settings, &start).map(|rights| rights.0)
}

#[test]
fn a_resume_names_what_a_new_session_would_go_by() {
    const SANDBOX: &str = "sandbox_workspace_write.writable_roots=[]";
    for (config, version, settings, expected) in [
        // Nothing set: what Codex does by itself, by the rule of the line in the form.
        (
            "",
            CODEX,
            json!({"approval_policy":null,"approvals_reviewer":null}),
            &[
                "approval_policy=on-request",
                "approvals_reviewer=auto_review",
                SANDBOX,
            ][..],
        ),
        (
            "sandbox_mode = 'read-only'",
            CODEX,
            json!({"sandbox_mode":"read-only"}),
            &[
                "approval_policy=on-request",
                "approvals_reviewer=user",
                SANDBOX,
            ],
        ),
        // The rule does not know this version: the person reviews.
        (
            "",
            "0.179.0",
            json!({}),
            &[
                "approval_policy=on-request",
                "approvals_reviewer=user",
                SANDBOX,
            ],
        ),
        // Nothing is reviewed.
        (
            "sandbox_mode = 'danger-full-access'",
            CODEX,
            json!({"sandbox_mode":"danger-full-access"}),
            &["approval_policy=on-request", SANDBOX],
        ),
        // The person's own values go as Codex says them, also from a file that adehq does not read.
        (
            "",
            CODEX,
            json!({"approval_policy":"never","approvals_reviewer":"user"}),
            &["approval_policy=never", "approvals_reviewer=user", SANDBOX],
        ),
        (
            "[projects.WORK]\ntrust_level = 'untrusted'",
            CODEX,
            json!({"approval_policy":"on-request","approvals_reviewer":"auto_review"}),
            &[
                "approval_policy=on-request",
                "approvals_reviewer=auto_review",
                SANDBOX,
            ],
        ),
    ] {
        let named = named(config, version, &settings).unwrap();
        assert_eq!(named, expected, "{config:?} {version} {settings}");
    }
}

#[test]
fn a_policy_with_parts_reads_back_as_the_same_policy() {
    let policy =
        json!({"granular":{"sandbox_approval":true,"rules":false,"mcp_elicitations":true}});
    let settings = json!({"approval_policy":policy, "approvals_reviewer":"user"});
    let named = named("", CODEX, &settings).unwrap();
    assert!(!named[0].contains(['"', '\'', ' ']), "{}", named[0]);
    let read: Value = toml::from_str(&named[0]).unwrap();
    assert_eq!(read, json!({"approval_policy":policy}));
}

#[test]
fn the_persons_own_folders_read_back_as_the_same_list() {
    let folders = json!([
        "/var/made-up-folder",
        "/srv/the person's, own",
        r"D:\made up\",
    ]);
    let settings = json!({"sandbox_workspace_write":{"writable_roots":folders}});
    let named = named("", CODEX, &settings).unwrap();
    let sandbox = named.last().unwrap();
    assert!(!sandbox.contains('"'), "{sandbox}");
    let read: Value = toml::from_str(sandbox).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn no_answer_is_made_up_where_codex_has_a_policy_of_its_own_or_says_something_else() {
    let untrusted = "[projects.WORK]\ntrust_level = 'untrusted'";
    assert_eq!(named(untrusted, CODEX, &json!({})), None);
    assert_eq!(named("approval_policy = ", CODEX, &json!({})), None);
    for policy in [
        json!(true),
        json!(""),
        json!("a\"b"),
        json!({"granular":{"rules":"some"}}),
    ] {
        let settings = json!({"approval_policy":policy});
        assert_eq!(named("", CODEX, &settings), None, "{settings}");
    }
    let settings = json!({"approvals_reviewer":["user"]});
    assert_eq!(named("", CODEX, &settings), None);
    for folders in [
        json!("/var"),
        json!([1]),
        json!(["/var/'''"]),
        json!(["/var\n"]),
    ] {
        let settings = json!({"sandbox_workspace_write":{"writable_roots":folders}});
        assert_eq!(named("", CODEX, &settings), None, "{settings}");
    }
}
