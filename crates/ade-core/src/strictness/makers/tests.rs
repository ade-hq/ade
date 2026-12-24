use serde_json::{Value, json};

use super::*;
use crate::{
    pick::POLICY_FILE,
    strictness::judge,
    usage::fixture::{AccountSpec, Fixture, reading, window},
    wire::{
        accounts::{AccountProjectEntry, AccountProjectSettings, LimitSource, LimitVerdict},
        strictness::StrictnessReview,
        tasks::{TaskIndependence, TaskRef},
    },
};

const PROJECT: &str = "0198c000-0000-7000-8000-0000000000a1";
const TASK: &str = "0198c000-0000-7000-8000-0000000000b1";
const WHOLE: &str = "0198c000-0000-7000-8000-0000000000b2";

fn project() -> Fixture {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    fixture
}

fn add(fixture: &Fixture, id: &'static str, client: AccountClient) {
    fixture.account(AccountSpec::new(id, client, 1));
}

fn counted(fixture: &Fixture) -> Vec<TaskVendor> {
    let makers = fixture.with(|store| makers(store, PROJECT)).unwrap();
    makers.into_iter().collect()
}

#[test]
fn two_accounts_of_one_maker_are_one_maker() {
    let fixture = project();
    assert!(counted(&fixture).is_empty());
    add(&fixture, "claude-1", AccountClient::ClaudeCode);
    add(&fixture, "claude-2", AccountClient::ClaudeCode);
    assert_eq!(counted(&fixture), [TaskVendor::Anthropic]);
    add(&fixture, "codex-1", AccountClient::Codex);
    assert_eq!(
        counted(&fixture),
        [TaskVendor::Anthropic, TaskVendor::Openai]
    );

    // Only what the project allows gives it a reviewer.
    let store = fixture.service.store_handle().unwrap();
    store
        .lock()
        .unwrap()
        .replace_project_accounts(&AccountProjectSettings {
            project_id: PROJECT.into(),
            auto_move: false,
            limit_share_percent: None,
            allowed: vec![AccountProjectEntry {
                account_id: "claude-2".into(),
                client: None,
                spend_cap: None,
            }],
        })
        .unwrap();
    assert_eq!(counted(&fixture), [TaskVendor::Anthropic]);
}

#[test]
fn an_antigravity_account_gives_two_makers_where_it_has_claude() {
    let account = |windows: &[&str]| {
        let fixture = project();
        let mut spec = AccountSpec::new("agy-1", AccountClient::Antigravity, 1);
        let windows = windows.iter().map(|name| window(name, Some(1.0), None));
        spec.reading = Some(reading(
            LimitSource::AgyUsage,
            1,
            LimitVerdict::Room,
            windows.collect(),
        ));
        fixture.account(spec);
        counted(&fixture)
    };
    let own = "Gemini Models.weekly";
    assert_eq!(account(&[own]), [TaskVendor::Google]);
    assert_eq!(
        account(&[own, "Claude and GPT models.weekly"]),
        [TaskVendor::Anthropic, TaskVendor::Google]
    );
}

#[test]
fn qwen_counts_by_the_names_that_another_computer_serves() {
    let fixture = project();
    add(&fixture, "qwen-1", AccountClient::QwenCode);
    let account = fixture.with(|store| store.account("qwen-1")).unwrap();
    let settings = account.unwrap().canonical.as_path().join("settings.json");
    let lists = |models: Value| {
        let text = json!({"modelProviders": {"openai": models}}).to_string();
        std::fs::write(&settings, format!("// mine\n{text}")).unwrap();
        counted(&fixture)
    };
    assert!(counted(&fixture).is_empty(), "no settings yet");
    for local in ["localhost:11434", "127.0.0.1:8080", "[::1]:1234", "0.0.0.0"] {
        let address = format!("http://{local}/v1");
        let found = lists(json!([{"id":"qwen3","baseUrl":address}]));
        assert!(found.is_empty(), "{local}: {found:?}");
    }
    assert_eq!(
        lists(json!([
            {"id":"qwen3-max"},
            {"id":"deepseek-v3","baseUrl":"https://models.example.invalid/v1"},
            {"id":"nobody-knows"}
        ])),
        [TaskVendor::Alibaba, TaskVendor::Deepseek]
    );
    std::fs::write(&settings, "{").unwrap();
    assert!(counted(&fixture).is_empty());
}

#[test]
fn a_local_model_counts_when_the_person_named_it_for_reviews() {
    let fixture = project();
    let paths = fixture.service.platform.paths.clone();
    let config = paths.dirs().config.clone();
    let store = fixture.service.store_handle().unwrap();
    store.lock().unwrap().set_profile_paths(paths);
    std::fs::create_dir_all(&config).unwrap();
    let mut policy: Value =
        serde_json::from_str(include_str!("../../pick/default-policy.json")).unwrap();
    policy["projects"][PROJECT] = json!({"kinds":{"review":[
        {"client":"open_code2","model":"zhipu/glm-5","tier":3,"effort":"high"}
    ]}});
    std::fs::write(config.join(POLICY_FILE), policy.to_string()).unwrap();
    add(&fixture, "claude-1", AccountClient::ClaudeCode);
    assert_eq!(counted(&fixture), [TaskVendor::Anthropic], "no OpenCode");
    add(&fixture, "opencode-1", AccountClient::OpenCode2);
    assert_eq!(
        counted(&fixture),
        [TaskVendor::Anthropic, TaskVendor::Zhipu]
    );
}

/// The review that counts for the task, in its step and in its policy.
fn review(fixture: &Fixture, change: &str) -> (Option<StrictnessReview>, TaskIndependence) {
    fixture.with(|store| {
        store.connection().execute_batch(change).unwrap();
        let reference = TaskRef::Id {
            task_id: TASK.into(),
        };
        let task = store.task(&reference).unwrap().unwrap();
        let judged = judge(store, &task).unwrap().unwrap();
        let shown = task.summary.strictness.map(|step| step.values.review);
        assert_eq!(judged.step.map(|step| step.values.review), shown);
        (shown, judged.policy.independence)
    })
}

/// Gives the project a policy: another session reviews, in two rounds at most.
fn by_role() -> String {
    let policy = json!({
        "prefix":"SHOP","target":{"branch":"main","remote":null},"independence":"role",
        "max_review_rounds":2,"handin":{"pushed":false,"ci":{"mode":"none"}},
        "ci":{"mode":"none"},"refuse_attribution":false,"require_files_named":false
    });
    format!("UPDATE projects SET task_policy = '{policy}'")
}

/// Event: a whole goes into the test branch, and its payment part goes into `main`, which has no
/// step of its own.
#[test]
fn a_critical_part_merged_elsewhere_keeps_the_step_of_the_whole() {
    let fixture = project();
    add(&fixture, "claude-1", AccountClient::ClaudeCode);
    let step = json!({"step":"usual","by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
    let into = |branch: &str| json!({"branch":branch,"remote":null}).to_string();
    let (policy, whole, part) = (by_role(), into("try"), into("main"));
    let seeded = format!(
        "{policy};
         INSERT INTO branch_strictness (project_id, branch, strictness)
         VALUES ('{PROJECT}', 'try', '{step}');
         INSERT INTO tasks (id, project_id, key, title, kind, state, last_step, created_by,
           created_at, opened_at, updated_at, parent_id, target)
         VALUES
           ('{WHOLE}', '{PROJECT}', 'SHOP-1', 'Whole', 'implementation', 'open', 'pm',
             '{{\"kind\":\"owner\"}}', 0, 0, 0, NULL, '{whole}'),
           ('{TASK}', '{PROJECT}', 'SHOP-2', 'Part', 'critical', 'open', 'pm',
             '{{\"kind\":\"owner\"}}', 0, 0, 0, '{WHOLE}', '{part}')"
    );
    let session = (Some(StrictnessReview::Session), TaskIndependence::Role);
    assert_eq!(review(&fixture, &seeded), session);
    add(&fixture, "codex-1", AccountClient::Codex);
    assert_eq!(
        review(&fixture, ""),
        (Some(StrictnessReview::Vendor), TaskIndependence::Vendor)
    );
    // Without any step the policy alone holds, as before.
    let bare = "DELETE FROM branch_strictness";
    assert_eq!(review(&fixture, bare), (None, TaskIndependence::Role));
}

#[test]
fn money_and_data_get_another_maker_where_the_project_has_one() {
    use StrictnessReview::{Session, Vendor};
    let fixture = project();
    add(&fixture, "claude-1", AccountClient::ClaudeCode);
    let project_step = |step: &str| {
        let step = json!({"step":step,"by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
        format!("UPDATE projects SET strictness = '{step}'")
    };
    let policy = by_role();
    let seeded = format!(
        "{policy};
         INSERT INTO tasks (id, project_id, key, title, kind, state, last_step, created_by,
           created_at, opened_at, updated_at)
         VALUES ('{TASK}', '{PROJECT}', 'SHOP-1', 'Task', 'critical', 'open', 'pm',
           '{{\"kind\":\"owner\"}}', 0, 0, 0)"
    );
    let role = TaskIndependence::Role;
    let vendor = TaskIndependence::Vendor;
    assert_eq!(review(&fixture, &seeded), (None, role));
    let usual = project_step("usual");
    assert_eq!(review(&fixture, &usual), (Some(Session), role));

    add(&fixture, "codex-1", AccountClient::Codex);
    assert_eq!(review(&fixture, ""), (Some(Vendor), vendor));
    let fast = project_step("fast");
    assert_eq!(review(&fixture, &fast), (Some(Session), role));
    let routine = format!("{usual}; UPDATE tasks SET kind = 'routine'");
    assert_eq!(review(&fixture, &routine), (Some(Session), role));

    // The second account goes while the task is under way.
    let gone = "UPDATE tasks SET kind = 'critical';
                UPDATE accounts SET removed_at = 1 WHERE id = 'codex-1'";
    assert_eq!(review(&fixture, gone), (Some(Session), role));
}
