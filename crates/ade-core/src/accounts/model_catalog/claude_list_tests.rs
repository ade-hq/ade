use std::{fs, path::Path};

use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;

const KNOWN: &[&str] = &["low", "medium", "high", "xhigh", "max", "ultracode"];

fn answer(models: Value) -> Vec<u8> {
    let response = json!({"subtype": "success", "request_id": "ade-models",
                          "response": {"models": models}});
    let line = json!({"type": "control_response", "response": response});
    format!("{{\"type\":\"system\"}}\n{line}\n").into_bytes()
}

#[test]
fn the_entries_stay_in_the_programs_order_and_the_default_is_no_entry() {
    let output = answer(json!([
        {"value": "default", "resolvedModel": "claude-opus-5-6"},
        {"value": "sonnet", "resolvedModel": "claude-sonnet-5-6", "displayName": "Sonnet",
         "supportsEffort": true, "supportedEffortLevels": ["low", "high", "xhigh", "invented"]},
        {"value": "opus", "resolvedModel": "claude-opus-5-6", "supportsEffort": true,
         "supportedEffortLevels": ["low", "high"], "overflow": false},
        {"value": "claude-opus-4-1", "supportsEffort": false, "overflow": true},
        {"value": "claude-sonnet-4-5[1m]", "supportsEffort": true},
    ]));
    assert!(answered(&output));
    let list = parse(&output, KNOWN).unwrap();
    assert_eq!(list.default.as_deref(), Some("claude-opus-5-6"));
    let rows: Vec<_> = list
        .models
        .iter()
        .map(|model| (model.id.as_str(), model.resolved_id.as_deref()))
        .collect();
    assert_eq!(
        rows,
        [
            ("sonnet", Some("claude-sonnet-5-6")),
            ("opus", Some("claude-opus-5-6")),
            ("claude-opus-4-1", None),
            ("claude-sonnet-4-5[1m]", None),
        ]
    );
    assert_eq!(list.models[0].display_name.as_deref(), Some("Sonnet"));
    let efforts = |index: usize| list.models[index].efforts.clone();
    let named = |names: &[&str]| Some(names.iter().map(|name| (*name).to_owned()).collect());
    // `ultracode` runs at `xhigh`.
    assert_eq!(efforts(0), named(&["low", "high", "xhigh", "ultracode"]));
    assert_eq!(efforts(1), named(&["low", "high"]));
    assert_eq!(efforts(2), named(&[]));
    assert_eq!(efforts(3), None);
}

#[test]
fn a_part_of_a_list_is_no_list() {
    let good = json!({"value": "opus"});
    for models in [
        json!([]),
        json!([{"value": "default"}]),
        json!([good, {"value": "two words"}]),
        json!([good, {"displayName": "No value"}]),
        json!(vec![good.clone(); 513]),
        json!("opus"),
    ] {
        assert_eq!(parse(&answer(models.clone()), KNOWN), None, "{models}");
    }
    let refused = br#"{"type":"control_response","response":{"subtype":"error","request_id":"ade-models","error":"Unsupported control request subtype: list_models"}}"#;
    assert!(answered(refused));
    assert_eq!(parse(refused, KNOWN), None);
    let other = br#"{"type":"control_response","response":{"subtype":"success","request_id":"ade-usage","response":{"models":[{"value":"opus"}]}}}"#;
    assert!(!answered(other));
    assert_eq!(parse(other, KNOWN), None);
}

/// The account's settings, the project's, the project's local ones, and the variable of the
/// launch. `None`: no such file or variable.
fn start_of(files: [Option<&str>; 3], launch: Option<&str>) -> Named {
    let root = TempDir::new().unwrap();
    let (home, project) = (root.path().join("home"), root.path().join("project"));
    let claude = project.join(".claude");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&claude).unwrap();
    let paths = [
        home.join("settings.json"),
        claude.join("settings.json"),
        claude.join("settings.local.json"),
    ];
    for (path, text) in paths.iter().zip(files) {
        if let Some(text) = text {
            fs::write(path, text).unwrap();
        }
    }
    named(&home, Some(Path::new(&project)), launch)
}

#[test]
fn the_default_row_goes_by_the_order_of_claude_code() {
    let model = |name: &str| Named::Model(name.into());
    let (haiku, sonnet) = (r#"{"model":"haiku"}"#, r#"{"model":"sonnet"}"#);
    let variable = r#"{"model":"sonnet","env":{"ANTHROPIC_MODEL":"claude-haiku-4-5"}}"#;
    assert_eq!(start_of([None, None, None], None), Named::ListDefault);
    assert_eq!(start_of([Some("{}"), None, None], None), Named::ListDefault);
    assert_eq!(start_of([Some(haiku), None, None], None), model("haiku"));
    assert_eq!(
        start_of([Some(haiku), Some(sonnet), None], None),
        model("sonnet")
    );
    let fable = r#"{"model":"fable"}"#;
    assert_eq!(
        start_of([Some(haiku), Some(sonnet), Some(fable)], None),
        model("fable")
    );
    assert_eq!(
        start_of([Some(haiku), None, None], Some("opus")),
        model("opus")
    );
    assert_eq!(
        start_of([Some(haiku), None, None], Some("")),
        model("haiku")
    );
    // The variable of the settings is over everything else.
    assert_eq!(
        start_of([Some(variable), Some(sonnet), None], Some("opus")),
        model("claude-haiku-4-5")
    );
    let nearer = r#"{"env":{"ANTHROPIC_MODEL":"fable"}}"#;
    assert_eq!(
        start_of([Some(variable), Some(nearer), None], None),
        model("fable")
    );
    for text in [r#"{"model":""}"#, r#"{"model":"default"}"#] {
        assert_eq!(start_of([Some(text), None, None], None), Named::ListDefault);
    }
}

#[test]
fn the_default_source_follows_the_winning_setting() {
    use super::super::DefaultModelSource::{LaunchEnvironment, ProjectSettings};

    let root = TempDir::new().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    let layer = project.join(".claude");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&layer).unwrap();
    fs::write(home.join("settings.json"), r#"{"model":"haiku"}"#).unwrap();
    fs::write(layer.join("settings.json"), r#"{"model":"sonnet"}"#).unwrap();

    assert_eq!(
        super::named_with_source(&home, Some(&project), None),
        (Named::Model("sonnet".into()), Some(ProjectSettings)),
    );
    assert_eq!(
        super::named_with_source(&home, Some(&project), Some("opus")),
        (Named::Model("opus".into()), Some(LaunchEnvironment)),
    );
    fs::write(
        layer.join("settings.local.json"),
        r#"{"env":{"ANTHROPIC_MODEL":"fable"}}"#,
    )
    .unwrap();
    assert_eq!(
        super::named_with_source(&home, Some(&project), Some("opus")),
        (Named::Model("fable".into()), Some(ProjectSettings)),
    );
}

#[test]
fn nothing_is_named_where_adehq_cannot_tell() {
    let haiku = r#"{"model":"haiku"}"#;
    for text in [
        r#"{"model":"opusplan"}"#,
        r#"{"model":7}"#,
        r#"{"model":"two words"}"#,
        "not settings",
        "[1]",
    ] {
        assert_eq!(
            start_of([Some(text), None, None], None),
            Named::Unknown,
            "{text}"
        );
        // A file that is nearer counts for nothing while a farther one cannot be read.
        assert_eq!(
            start_of([Some(haiku), Some(text), None], None),
            Named::Unknown,
            "{text}"
        );
    }
}
