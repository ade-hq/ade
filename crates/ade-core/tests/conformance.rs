use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{self, Write},
    path::Path,
};

use ade_core::wire::{
    DecodeError, RequestDecoder, account_keys, accounts, agents,
    common::ErrorCode,
    control,
    envelope::{Failure, Frame, Success},
    events::{StreamEvent, SubscriptionEvent, SubscriptionNotice},
    lan, local_models, meetings, projects, remote,
    requests::{EmptyArgs, Request},
    search, session, sprints, strictness, tasks,
    telemetry::ProjectCiResponse,
    terminals, usage, worktrees,
};
use boon::{Compiler, SchemaIndex, Schemas as CompiledSchemas, SchemeUrlLoader};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

const ROOT: &str = "https://ade.invalid/core-ipc/v1/";
const ENVELOPE: &str = "envelope.schema.json";
const ERROR_V1: &str = "envelope.schema.json#/$defs/error_response_v1";
const ACCOUNTS: &str = "accounts.schema.json#/$defs/";
const AGENTS: &str = "agents.schema.json#/$defs/";
const TASKS: &str = "tasks.schema.json#/$defs/";
const USAGE: &str = "usage.schema.json#/$defs/";
const LOCAL_MODELS: &str = "local_models.schema.json#/$defs/";
/// The five requests of feature `create_project` (projects.md 2).
const CREATE_PROJECT: [&str; 5] = [
    "projects.schema.json#/$defs/plan_request",
    "projects.schema.json#/$defs/create_request",
    "projects.schema.json#/$defs/create_choose_account_request",
    "projects.schema.json#/$defs/create_cancel_request",
    "projects.schema.json#/$defs/creation_dismiss_request",
];

fn creates(reference: &str) -> bool {
    CREATE_PROJECT.contains(&reference)
}

#[derive(Deserialize)]
struct Cases {
    cases: Vec<Example>,
}

#[derive(Deserialize)]
struct Example {
    name: String,
    #[serde(rename = "ref")]
    reference: String,
    message: Value,
}

type Schemas = BTreeMap<String, Value>;

struct SchemaRegistry {
    compiler: Compiler,
    compiled: CompiledSchemas,
}

impl SchemaRegistry {
    fn new(schemas: &Schemas) -> Self {
        let mut compiler = Compiler::new();
        compiler.use_loader(Box::new(SchemeUrlLoader::new()));
        for (file, schema) in schemas {
            let id = format!("{ROOT}{file}");
            assert_eq!(schema["$id"], id);
            compiler.add_resource(&id, schema.clone()).unwrap();
        }
        Self {
            compiler,
            compiled: CompiledSchemas::new(),
        }
    }

    fn compile(&mut self, reference: &str) -> SchemaIndex {
        self.compiler
            .compile(&format!("{ROOT}{reference}"), &mut self.compiled)
            .unwrap_or_else(|error| panic!("{reference}: {error}"))
    }

    fn assert_valid(&self, schema: SchemaIndex, message: &Value, case: &str) {
        self.compiled
            .validate(message, schema)
            .unwrap_or_else(|error| panic!("{case}: {error:#}"));
    }
}

const APPLICATORS: &[&str] = &["allOf", "anyOf", "oneOf"];
const BRANCHES: &[&str] = &["then", "else"];

fn declares_properties(
    schemas: &Schemas,
    file: &str,
    schema: &Value,
    visited: &mut HashSet<String>,
) -> bool {
    if schema.get("properties").is_some() {
        return true;
    }
    if let Some(reference) = schema["$ref"].as_str() {
        let (document, pointer) = reference.split_once('#').unwrap();
        let document = if document.is_empty() { file } else { document };
        if visited.insert(format!("{document}#{pointer}"))
            && declares_properties(
                schemas,
                document,
                schemas[document].pointer(pointer).unwrap(),
                visited,
            )
        {
            return true;
        }
    }
    APPLICATORS.iter().any(|key| {
        schema[*key].as_array().is_some_and(|operands| {
            operands
                .iter()
                .any(|operand| declares_properties(schemas, file, operand, visited))
        })
    }) || BRANCHES.iter().any(|key| {
        schema
            .get(key)
            .is_some_and(|branch| declares_properties(schemas, file, branch, visited))
    })
}

/// Close declarations at value positions per §2.10. In-place applicators
/// contribute fields at the enclosing position. The `if` and `not` tests
/// contribute none and are left untouched.
fn close_values(schemas: &Schemas, file: &str, schema: &mut Value, value_position: bool) {
    if value_position && declares_properties(schemas, file, schema, &mut HashSet::new()) {
        schema["unevaluatedProperties"] = Value::Bool(false);
    }
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
        for property in properties.values_mut() {
            close_values(schemas, file, property, true);
        }
    }
    if let Some(items) = object.get_mut("items") {
        close_values(schemas, file, items, true);
    }
    for key in APPLICATORS {
        if let Some(operands) = object.get_mut(*key).and_then(Value::as_array_mut) {
            for operand in operands {
                close_values(schemas, file, operand, false);
            }
        }
    }
    for key in BRANCHES {
        if let Some(branch) = object.get_mut(*key) {
            close_values(schemas, file, branch, false);
        }
    }
}

fn strict_output_schemas(open: &Schemas) -> Schemas {
    let mut strict = open.clone();
    for (file, schema) in &mut strict {
        for (name, definition) in schema["$defs"].as_object_mut().unwrap() {
            let output = name.ends_with("_response")
                || name == "error_response_v1"
                || (file == "session.schema.json" && matches!(name.as_str(), "welcome" | "bye"))
                || (file == "events.schema.json" && name != "core_data");
            close_values(open, file, definition, output);
        }
    }
    strict
}

fn round_trip<T: DeserializeOwned + Serialize>(example: &Example) -> Value {
    let typed = serde_json::from_value::<T>(example.message.clone())
        .unwrap_or_else(|error| panic!("{} failed Rust decoding: {error}", example.name));
    serde_json::to_value(typed).unwrap()
}

fn response(example: &Example) -> Value {
    match example.reference.as_str() {
        "speech.schema.json#/$defs/state_response"
        | "speech.schema.json#/$defs/download_response"
        | "speech.schema.json#/$defs/cancel_download_response"
        | "speech.schema.json#/$defs/delete_response" => round_trip::<Success<Value>>(example),
        "speech.schema.json#/$defs/speak_response" => {
            #[derive(Deserialize, Serialize)]
            struct Job {
                job_id: uuid::Uuid,
                stream_id: u32,
            }
            round_trip::<Success<Job>>(example)
        }
        "speech.schema.json#/$defs/next_response" | "speech.schema.json#/$defs/stop_response" => {
            round_trip::<Success<EmptyArgs>>(example)
        }
        "agents.schema.json#/$defs/codex_task_starts_response" => {
            #[derive(Deserialize, Serialize)]
            struct Result {
                starts: Vec<agents::CodexTaskStartView>,
            }
            round_trip::<Success<Result>>(example)
        }
        "agents.schema.json#/$defs/codex_task_start_action_response" => {
            round_trip::<Success<EmptyArgs>>(example)
        }
        "agents.schema.json#/$defs/codex_task_setup_response" => {
            round_trip::<Success<terminals::TerminalResult>>(example)
        }
        "agents.schema.json#/$defs/adapter_prompt_context_response" => {
            round_trip::<Success<agents::PromptContextResult>>(example)
        }
        "agents.schema.json#/$defs/adapter_stop_context_response" => {
            round_trip::<Success<agents::StopContextResult>>(example)
        }
        "tasks.schema.json#/$defs/task_list_response" => {
            round_trip::<Success<tasks::TaskListResult>>(example)
        }
        "tasks.schema.json#/$defs/task_get_response" => {
            round_trip::<Success<tasks::TaskGetResult>>(example)
        }
        "tasks.schema.json#/$defs/task_diff_response" => {
            round_trip::<Success<tasks::TaskDiffResult>>(example)
        }
        "tasks.schema.json#/$defs/task_events_response" => {
            round_trip::<Success<tasks::TaskEventsResult>>(example)
        }
        "tasks.schema.json#/$defs/task_report_response" => {
            round_trip::<Success<tasks::TaskReportResult>>(example)
        }
        "tasks.schema.json#/$defs/task_create_response" => {
            round_trip::<Success<tasks::TaskResult>>(example)
        }
        "tasks.schema.json#/$defs/task_update_response"
        | "tasks.schema.json#/$defs/task_comment_response"
        | "tasks.schema.json#/$defs/task_archive_response" => {
            round_trip::<Success<tasks::TaskResult>>(example)
        }
        "tasks.schema.json#/$defs/sprint_list_response" => {
            round_trip::<Success<sprints::SprintListResult>>(example)
        }
        "tasks.schema.json#/$defs/sprint_get_response" => {
            round_trip::<Success<sprints::SprintGetResult>>(example)
        }
        "tasks.schema.json#/$defs/sprint_preview_response" => {
            round_trip::<Success<sprints::SprintPreview>>(example)
        }
        "tasks.schema.json#/$defs/sprint_create_response"
        | "tasks.schema.json#/$defs/sprint_update_response"
        | "tasks.schema.json#/$defs/sprint_start_response"
        | "tasks.schema.json#/$defs/sprint_complete_response" => {
            round_trip::<Success<sprints::SprintResult>>(example)
        }
        "tasks.schema.json#/$defs/task_dispatch_response" => {
            round_trip::<Success<tasks::TaskResult>>(example)
        }
        "tasks.schema.json#/$defs/task_return_response" => {
            round_trip::<Success<tasks::TaskResult>>(example)
        }
        "tasks.schema.json#/$defs/task_recall_response" => {
            round_trip::<Success<tasks::TaskResult>>(example)
        }
        "tasks.schema.json#/$defs/task_reassign_response" => {
            round_trip::<Success<tasks::TaskReassignResult>>(example)
        }
        "tasks.schema.json#/$defs/task_close_response" => {
            round_trip::<Success<tasks::TaskResult>>(example)
        }
        "tasks.schema.json#/$defs/task_reopen_response"
        | "tasks.schema.json#/$defs/task_not_done_seen_response" => {
            round_trip::<Success<tasks::TaskResult>>(example)
        }
        "tasks.schema.json#/$defs/task_policy_get_response" => {
            round_trip::<Success<tasks::TaskPolicyResult>>(example)
        }
        "tasks.schema.json#/$defs/task_policy_set_response" => {
            round_trip::<Success<tasks::TaskPolicyResult>>(example)
        }
        "tasks.schema.json#/$defs/strictness_get_response" => {
            round_trip::<Success<strictness::StrictnessGetResult>>(example)
        }
        "tasks.schema.json#/$defs/strictness_set_response" => {
            round_trip::<Success<strictness::StrictnessSetResult>>(example)
        }
        "tasks.schema.json#/$defs/mail_send_response" => {
            round_trip::<Success<tasks::MailResult>>(example)
        }
        "tasks.schema.json#/$defs/mail_inbox_response" => {
            round_trip::<Success<tasks::MailInboxResult>>(example)
        }
        "tasks.schema.json#/$defs/mail_ack_response" => {
            round_trip::<Success<tasks::MailAckResult>>(example)
        }
        "tasks.schema.json#/$defs/mail_list_response" => {
            round_trip::<Success<tasks::MailListResult>>(example)
        }
        "tasks.schema.json#/$defs/event_wait_response" => {
            round_trip::<Success<tasks::EventWaitResult>>(example)
        }
        "tasks.schema.json#/$defs/review_submit_response" => {
            round_trip::<Success<tasks::TaskResult>>(example)
        }
        "tasks.schema.json#/$defs/review_resolve_response" => {
            round_trip::<Success<tasks::TaskResult>>(example)
        }
        "tasks.schema.json#/$defs/review_verify_fix_response" => {
            round_trip::<Success<tasks::TaskResult>>(example)
        }
        "tasks.schema.json#/$defs/review_allow_same_maker_response" => {
            round_trip::<Success<tasks::TaskResult>>(example)
        }
        "tasks.schema.json#/$defs/merge_check_response" => {
            round_trip::<Success<tasks::MergeCheckResult>>(example)
        }
        "tasks.schema.json#/$defs/merge_approve_response" => {
            round_trip::<Success<tasks::MergeReceiptResult>>(example)
        }
        "tasks.schema.json#/$defs/merge_record_response" => {
            round_trip::<Success<tasks::MergeReceiptResult>>(example)
        }
        "accounts.schema.json#/$defs/generator_get_response" => {
            round_trip::<Success<accounts::GeneratorOptions>>(example)
        }
        "accounts.schema.json#/$defs/generator_preview_response" => {
            round_trip::<Success<accounts::GeneratorPreview>>(example)
        }
        "accounts.schema.json#/$defs/generator_layer_response" => {
            round_trip::<Success<accounts::GeneratorLayerResult>>(example)
        }
        "accounts.schema.json#/$defs/detect_response" => {
            round_trip::<Success<accounts::DetectResult>>(example)
        }
        "accounts.schema.json#/$defs/client_icons_response" => {
            round_trip::<Success<accounts::ClientIconsResult>>(example)
        }
        "accounts.schema.json#/$defs/probe_home_response" => {
            round_trip::<Success<accounts::ProbeHomeResult>>(example)
        }
        "accounts.schema.json#/$defs/list_response" => {
            round_trip::<Success<accounts::ListResult>>(example)
        }
        "accounts.schema.json#/$defs/profile_review_response" => {
            round_trip::<Success<accounts::ProfileReview>>(example)
        }
        "accounts.schema.json#/$defs/profile_confirm_response" => {
            round_trip::<Success<accounts::ProfileRegistration>>(example)
        }
        "accounts.schema.json#/$defs/profile_cancel_response" => {
            round_trip::<Success<accounts::ProfileCancellation>>(example)
        }
        "accounts.schema.json#/$defs/import_preview_response" => {
            round_trip::<Success<accounts::ImportPreview>>(example)
        }
        "accounts.schema.json#/$defs/import_confirm_response" => {
            round_trip::<Success<accounts::ImportReceipt>>(example)
        }
        "accounts.schema.json#/$defs/import_cancel_response"
        | "accounts.schema.json#/$defs/key_cleanup_response" => {
            round_trip::<Success<EmptyArgs>>(example)
        }
        "accounts.schema.json#/$defs/own_skills_get_response" => {
            round_trip::<Success<accounts::OwnSkills>>(example)
        }
        "accounts.schema.json#/$defs/own_skills_preview_response" => {
            round_trip::<Success<accounts::OwnSkillsPreview>>(example)
        }
        "accounts.schema.json#/$defs/own_skills_set_response" => {
            round_trip::<Success<accounts::OwnSkills>>(example)
        }
        "accounts.schema.json#/$defs/register_response" => {
            round_trip::<Success<accounts::RegisterResult>>(example)
        }
        "accounts.schema.json#/$defs/key_add_response"
        | "accounts.schema.json#/$defs/key_replace_response" => {
            round_trip::<Success<account_keys::KeyAdded>>(example)
        }
        "accounts.schema.json#/$defs/key_check_response" => {
            round_trip::<Success<account_keys::KeyChecked>>(example)
        }
        "accounts.schema.json#/$defs/create_response"
        | "accounts.schema.json#/$defs/spending_set_response"
        | "accounts.schema.json#/$defs/key_remove_response" => {
            round_trip::<Success<accounts::AccountResult>>(example)
        }
        "accounts.schema.json#/$defs/update_response" => {
            round_trip::<Success<accounts::AccountResult>>(example)
        }
        "accounts.schema.json#/$defs/set_default_response" => {
            round_trip::<Success<accounts::SetDefaultResult>>(example)
        }
        "accounts.schema.json#/$defs/remove_response" => {
            round_trip::<Success<accounts::RemoveResult>>(example)
        }
        "accounts.schema.json#/$defs/check_sign_in_response" => {
            round_trip::<Success<accounts::AccountResult>>(example)
        }
        "accounts.schema.json#/$defs/pace_set_response" => {
            round_trip::<Success<accounts::PaceSetResult>>(example)
        }
        "accounts.schema.json#/$defs/read_limits_response" => {
            round_trip::<Success<accounts::ReadLimitsResult>>(example)
        }
        "accounts.schema.json#/$defs/qwen_console_report_response" => {
            round_trip::<Success<ade_core::wire::JsonObject>>(example)
        }
        "accounts.schema.json#/$defs/sign_in_response" => {
            round_trip::<Success<accounts::SignInResult>>(example)
        }
        "accounts.schema.json#/$defs/model_options_response"
        | "accounts.schema.json#/$defs/model_options_refresh_response" => {
            round_trip::<Success<accounts::ModelOptionsResult>>(example)
        }
        "accounts.schema.json#/$defs/resolve_response" => {
            round_trip::<Success<accounts::ResolveResult>>(example)
        }
        "accounts.schema.json#/$defs/move_response"
        | "accounts.schema.json#/$defs/move_get_response" => {
            round_trip::<Success<accounts::MoveResult>>(example)
        }
        "accounts.schema.json#/$defs/move_preview_response" => {
            round_trip::<Success<accounts::MovePreviewResult>>(example)
        }
        "accounts.schema.json#/$defs/install_response"
        | "accounts.schema.json#/$defs/install_get_response" => {
            round_trip::<Success<accounts::InstallResult>>(example)
        }
        "accounts.schema.json#/$defs/project_get_response"
        | "accounts.schema.json#/$defs/project_set_response" => {
            round_trip::<Success<accounts::AccountProjectResult>>(example)
        }
        "accounts.schema.json#/$defs/plan_get_response"
        | "accounts.schema.json#/$defs/plan_set_response"
        | "accounts.schema.json#/$defs/plan_preview_response"
        | "accounts.schema.json#/$defs/limit_policy_get_response"
        | "accounts.schema.json#/$defs/limit_policy_set_response" => {
            round_trip::<Success<ade_core::wire::JsonObject>>(example)
        }
        "accounts.schema.json#/$defs/projection_get_response"
        | "accounts.schema.json#/$defs/projection_apply_response"
        | "accounts.schema.json#/$defs/projection_rollback_response" => {
            round_trip::<Success<accounts::ProjectionResult>>(example)
        }
        "accounts.schema.json#/$defs/projection_resolve_response" => {
            round_trip::<Success<accounts::ProjectionResolveResult>>(example)
        }
        "agents.schema.json#/$defs/start_response" => round_trip::<agents::StartResponse>(example),
        "agents.schema.json#/$defs/refused_start_get_response" => {
            round_trip::<Success<ade_core::wire::JsonObject>>(example)
        }
        "agents.schema.json#/$defs/refused_start_dismiss_response" => {
            round_trip::<Success<EmptyArgs>>(example)
        }
        "agents.schema.json#/$defs/relaunch_response" => {
            round_trip::<agents::RelaunchResponse>(example)
        }
        "agents.schema.json#/$defs/stop_response" => round_trip::<agents::StopResponse>(example),
        "agents.schema.json#/$defs/usage_response" => round_trip::<agents::UsageResponse>(example),
        "agents.schema.json#/$defs/dialogue_read_response" => {
            round_trip::<agents::DialogueReadResponse>(example)
        }
        "agents.schema.json#/$defs/dialogue_configure_codex_response" => {
            round_trip::<Success<agents::CodexDialogueSetup>>(example)
        }
        "agents.schema.json#/$defs/dialogue_turn_response" => {
            round_trip::<Success<agents::DialogueTurnResult>>(example)
        }
        "agents.schema.json#/$defs/handover_pack_response" => {
            round_trip::<agents::HandoverPackResponse>(example)
        }
        "agents.schema.json#/$defs/handover_confirm_response" => {
            round_trip::<agents::HandoverConfirmResponse>(example)
        }
        "agents.schema.json#/$defs/role_set_sandbox_response"
        | "agents.schema.json#/$defs/role_set_profile_response" => {
            round_trip::<Success<control::RoleResult>>(example)
        }
        "agents.schema.json#/$defs/role_apply_permission_default_response" => {
            round_trip::<Success<agents::ApplyPermissionDefaultResult>>(example)
        }
        "agents.schema.json#/$defs/local_models_response" => {
            round_trip::<Success<agents::LocalModelsResult>>(example)
        }
        "agents.schema.json#/$defs/client_prompts_response" => {
            round_trip::<Success<agents::ClientPromptsResult>>(example)
        }
        "agents.schema.json#/$defs/question_response" => {
            round_trip::<Success<agents::QuestionResult>>(example)
        }
        "agents.schema.json#/$defs/go_on_response" => {
            round_trip::<Success<agents::GoOnResult>>(example)
        }
        "agents.schema.json#/$defs/answer_response" => {
            round_trip::<Success<agents::AnswerResult>>(example)
        }
        "agents.schema.json#/$defs/role_list_response" => {
            round_trip::<agents::RoleListResponse>(example)
        }
        "agents.schema.json#/$defs/role_remove_response" => {
            round_trip::<agents::RoleRemoveResponse>(example)
        }
        "agents.schema.json#/$defs/role_recovery_set_response" => {
            round_trip::<Success<control::RoleResult>>(example)
        }
        "agents.schema.json#/$defs/role_recovery_history_response" => {
            round_trip::<Success<agents::RecoveryHistoryResult>>(example)
        }
        "meetings.schema.json#/$defs/list_response" => {
            round_trip::<Success<meetings::ListResult>>(example)
        }
        "meetings.schema.json#/$defs/import_response" => {
            round_trip::<Success<meetings::ImportResult>>(example)
        }
        "meetings.schema.json#/$defs/get_response" => {
            round_trip::<Success<meetings::GetResult>>(example)
        }
        "meetings.schema.json#/$defs/cancel_response"
        | "meetings.schema.json#/$defs/delete_response"
        | "meetings.schema.json#/$defs/edit_response" => {
            round_trip::<Success<ade_core::wire::requests::EmptyArgs>>(example)
        }
        "session.schema.json#/$defs/status_response" => {
            round_trip::<session::StatusResponse>(example)
        }
        "session.schema.json#/$defs/set_close_behavior_response" => {
            round_trip::<Success<session::SetCloseBehaviorArgs>>(example)
        }
        "session.schema.json#/$defs/prepare_window_close_response" => {
            round_trip::<Success<session::WindowCloseResult>>(example)
        }
        "session.schema.json#/$defs/cancel_window_close_response"
        | "session.schema.json#/$defs/dismiss_restore_summary_response" => {
            round_trip::<Success<ade_core::wire::requests::EmptyArgs>>(example)
        }
        "session.schema.json#/$defs/settings_list_response" => {
            round_trip::<Success<ade_core::wire::settings::SettingsListResult>>(example)
        }
        "session.schema.json#/$defs/settings_get_response"
        | "session.schema.json#/$defs/settings_set_response"
        | "session.schema.json#/$defs/settings_reset_response" => {
            round_trip::<Success<ade_core::wire::settings::SettingResult>>(example)
        }
        "session.schema.json#/$defs/autostart_response"
        | "session.schema.json#/$defs/set_autostart_response" => {
            round_trip::<Success<session::AutostartStatus>>(example)
        }
        "session.schema.json#/$defs/set_folder_trust_response" => {
            round_trip::<session::SetFolderTrustResponse>(example)
        }
        "session.schema.json#/$defs/set_projects_root_response" => {
            round_trip::<session::SetProjectsRootResponse>(example)
        }
        "session.schema.json#/$defs/reload_env_response" => {
            round_trip::<session::ReloadEnvironmentResponse>(example)
        }
        "session.schema.json#/$defs/subscribe_response" => {
            round_trip::<session::SubscribeResponse>(example)
        }
        "session.schema.json#/$defs/unsubscribe_response" => {
            round_trip::<session::UnsubscribeResponse>(example)
        }
        "session.schema.json#/$defs/operation_get_response" => {
            round_trip::<session::OperationGetResponse>(example)
        }
        "session.schema.json#/$defs/notifications_status_response"
        | "session.schema.json#/$defs/notifications_configure_response"
        | "session.schema.json#/$defs/notifications_connect_telegram_response"
        | "session.schema.json#/$defs/notifications_disconnect_telegram_response" => {
            round_trip::<session::NotificationStatusResponse>(example)
        }
        "projects.schema.json#/$defs/branches_response" => {
            round_trip::<Success<projects::BranchesResult>>(example)
        }
        "projects.schema.json#/$defs/branch_prepare_response" => {
            round_trip::<Success<projects::PrepareBranchResult>>(example)
        }
        "projects.schema.json#/$defs/ci_response" => round_trip::<ProjectCiResponse>(example),
        "projects.schema.json#/$defs/run_show_response" => {
            round_trip::<Success<ade_core::wire::JsonObject>>(example)
        }
        "projects.schema.json#/$defs/run_set_response"
        | "projects.schema.json#/$defs/run_clear_response" => {
            round_trip::<Success<EmptyArgs>>(example)
        }
        "projects.schema.json#/$defs/run_start_response" => {
            round_trip::<Success<terminals::TerminalResult>>(example)
        }
        "projects.schema.json#/$defs/run_stop_response" => {
            round_trip::<Success<terminals::CloseResult>>(example)
        }
        "projects.schema.json#/$defs/agents_stop_all_response"
        | "projects.schema.json#/$defs/agents_start_all_response" => {
            round_trip::<Success<projects::AgentsBatchResult>>(example)
        }
        "projects.schema.json#/$defs/list_response" => {
            round_trip::<projects::ListResponse>(example)
        }
        "projects.schema.json#/$defs/register_response" => {
            round_trip::<projects::RegisterResponse>(example)
        }
        "projects.schema.json#/$defs/memory_preview_response" => {
            round_trip::<Success<projects::MemoryPreview>>(example)
        }
        "projects.schema.json#/$defs/memory_confirm_response" => {
            round_trip::<Success<EmptyArgs>>(example)
        }
        "projects.schema.json#/$defs/plan_response" => {
            round_trip::<projects::PlanResponse>(example)
        }
        "projects.schema.json#/$defs/create_response"
        | "projects.schema.json#/$defs/create_choose_account_response" => {
            round_trip::<projects::CreateResponse>(example)
        }
        "projects.schema.json#/$defs/create_cancel_response" => {
            round_trip::<projects::CancelResponse>(example)
        }
        "projects.schema.json#/$defs/creation_dismiss_response" => {
            round_trip::<projects::DismissResponse>(example)
        }
        "projects.schema.json#/$defs/sandbox_create_response" => {
            round_trip::<projects::SandboxCreateResponse>(example)
        }
        "projects.schema.json#/$defs/remove_response"
        | "projects.schema.json#/$defs/sandbox_remove_response" => {
            round_trip::<projects::RemoveResponse>(example)
        }
        "worktrees.schema.json#/$defs/list_response" => {
            round_trip::<worktrees::ListResponse>(example)
        }
        "worktrees.schema.json#/$defs/create_response" => {
            round_trip::<worktrees::CreateResponse>(example)
        }
        "worktrees.schema.json#/$defs/remove_response" => {
            round_trip::<worktrees::RemoveResponse>(example)
        }
        "worktrees.schema.json#/$defs/pin_response" => {
            round_trip::<worktrees::PinResponse>(example)
        }
        "worktrees.schema.json#/$defs/cleanup_plan_response" => {
            round_trip::<worktrees::CleanupPlanResponse>(example)
        }
        "worktrees.schema.json#/$defs/cleanup_log_response" => {
            round_trip::<worktrees::CleanupLogResponse>(example)
        }
        "worktrees.schema.json#/$defs/changes_response" => {
            round_trip::<worktrees::ChangesResponse>(example)
        }
        "worktrees.schema.json#/$defs/commits_response" => {
            round_trip::<worktrees::CommitsResponse>(example)
        }
        "terminals.schema.json#/$defs/list_response" => {
            round_trip::<terminals::ListResponse>(example)
        }
        "terminals.schema.json#/$defs/create_response" => {
            round_trip::<terminals::CreateResponse>(example)
        }
        "terminals.schema.json#/$defs/attach_response" => {
            round_trip::<terminals::AttachResponse>(example)
        }
        "terminals.schema.json#/$defs/detach_response" => {
            round_trip::<terminals::DetachResponse>(example)
        }
        "terminals.schema.json#/$defs/input_response" => {
            round_trip::<terminals::InputResponse>(example)
        }
        "terminals.schema.json#/$defs/resize_response" => {
            round_trip::<terminals::ResizeResponse>(example)
        }
        "terminals.schema.json#/$defs/signal_response" => {
            round_trip::<terminals::SignalResponse>(example)
        }
        "terminals.schema.json#/$defs/rename_response" => {
            round_trip::<terminals::RenameResponse>(example)
        }
        "terminals.schema.json#/$defs/file_response" => {
            round_trip::<terminals::FileResponse>(example)
        }
        "terminals.schema.json#/$defs/close_response" => {
            round_trip::<terminals::CloseResponse>(example)
        }
        "terminals.schema.json#/$defs/respawn_response" => {
            round_trip::<terminals::RespawnResponse>(example)
        }
        "usage.schema.json#/$defs/limits_response" => {
            round_trip::<usage::UsageLimitsResponse>(example)
        }
        "usage.schema.json#/$defs/limits_watch_response" => {
            round_trip::<Success<EmptyArgs>>(example)
        }
        "usage.schema.json#/$defs/spend_response" => {
            round_trip::<usage::UsageSpendResponse>(example)
        }
        "usage.schema.json#/$defs/models_response" => {
            round_trip::<usage::UsageModelsResponse>(example)
        }
        "search.schema.json#/$defs/query_response" => {
            round_trip::<Success<search::QueryResult>>(example)
        }
        "local_models.schema.json#/$defs/get_response"
        | "local_models.schema.json#/$defs/action_response" => {
            round_trip::<Success<local_models::View>>(example)
        }
        "lan.schema.json#/$defs/status_response" => round_trip::<lan::StatusResponse>(example),
        "lan.schema.json#/$defs/configure_response" => {
            round_trip::<lan::ConfigureResponse>(example)
        }
        "lan.schema.json#/$defs/pairing_code_response" => {
            round_trip::<lan::PairingCodeResponse>(example)
        }
        "lan.schema.json#/$defs/device_list_response" => {
            round_trip::<lan::DeviceListResponse>(example)
        }
        "lan.schema.json#/$defs/device_revoke_response" => {
            round_trip::<lan::RevokeResponse>(example)
        }
        "lan.schema.json#/$defs/device_pair_response" => round_trip::<lan::PairResponse>(example),
        "remote.schema.json#/$defs/status_response" => {
            round_trip::<remote::StatusResponse>(example)
        }
        "remote.schema.json#/$defs/pairing_offer_response" => {
            round_trip::<remote::PairingOfferResponse>(example)
        }
        "remote.schema.json#/$defs/pair_response" => round_trip::<remote::PairResponse>(example),
        "control.schema.json#/$defs/context_response" => {
            round_trip::<Success<control::ContextResult>>(example)
        }
        "control.schema.json#/$defs/approval_wait_response" => {
            round_trip::<Success<control::ApprovalResult>>(example)
        }
        "control.schema.json#/$defs/approval_list_response" => {
            round_trip::<Success<control::ApprovalListResult>>(example)
        }
        "control.schema.json#/$defs/approval_decide_response" => {
            round_trip::<Success<control::ApprovalResult>>(example)
        }
        "control.schema.json#/$defs/overage_list_response" => {
            round_trip::<Success<control::OverageResult>>(example)
        }
        "control.schema.json#/$defs/overage_set_response" => {
            round_trip::<Success<control::OverageResult>>(example)
        }
        "control.schema.json#/$defs/session_open_response" => {
            round_trip::<Success<control::SessionOpenResult>>(example)
        }
        "control.schema.json#/$defs/session_list_response" => {
            round_trip::<Success<control::SessionListResult>>(example)
        }
        "control.schema.json#/$defs/session_end_response" => {
            round_trip::<Success<control::SessionResult>>(example)
        }
        "control.schema.json#/$defs/adapter_compaction_context_response" => {
            round_trip::<Success<control::CompactionContextResult>>(example)
        }
        "control.schema.json#/$defs/role_set_control_response" => {
            round_trip::<Success<control::RoleResult>>(example)
        }
        "control.schema.json#/$defs/role_keep_response" => {
            round_trip::<Success<control::RoleResult>>(example)
        }
        "control.schema.json#/$defs/role_reap_response" => {
            round_trip::<Success<control::ReapResult>>(example)
        }
        "control.schema.json#/$defs/project_set_agent_mode_response" => {
            round_trip::<Success<control::SetAgentModeResult>>(example)
        }
        "control.schema.json#/$defs/terminal_read_response" => {
            round_trip::<Success<control::ReadResult>>(example)
        }
        "control.schema.json#/$defs/terminal_send_response" => {
            round_trip::<Success<control::SendResult>>(example)
        }
        "terminals.schema.json#/$defs/attachment_put_response" => {
            round_trip::<Success<ade_core::wire::attachments::PutResult>>(example)
        }
        "control.schema.json#/$defs/terminal_wait_response" => {
            round_trip::<Success<control::WaitResult>>(example)
        }
        unknown => panic!(
            "{} has no typed success response for {unknown}",
            example.name
        ),
    }
}

fn control_example(example: &Example) -> bool {
    example.reference.starts_with("control.schema.json#/$defs/")
        || example.message["args"].get("control").is_some()
}

fn local_models_value(example: &Example) -> Option<Value> {
    Some(match example.reference.strip_prefix(LOCAL_MODELS)? {
        "empty" => round_trip::<EmptyArgs>(example),
        "action" => round_trip::<local_models::Action>(example),
        "view" => round_trip::<local_models::View>(example),
        "installed_model" => round_trip::<local_models::InstalledModel>(example),
        "catalogue_model" => round_trip::<local_models::CatalogueModel>(example),
        "job" => round_trip::<local_models::Job>(example),
        "problem" => round_trip::<local_models::Problem>(example),
        _ => return None,
    })
}

fn decode_example(
    decoder: &RequestDecoder,
    example: &Example,
    message: Value,
) -> Result<ade_core::wire::requests::Request, DecodeError> {
    let control = control_example(example);
    let tasks =
        example.reference.starts_with(TASKS) || example.message["args"].get("task").is_some();
    decoder.decode_with_extensions(
        message,
        tasks || control || example.reference.starts_with(AGENTS),
        control || example.reference.starts_with(ACCOUNTS),
        creates(&example.reference),
        example.reference.starts_with(USAGE),
        (control, tasks),
    )
}

fn typed(example: &Example, decoder: &RequestDecoder) -> Value {
    match example.message["t"].as_str().unwrap() {
        "req" if example.reference.ends_with("_request") => {
            let request =
                decode_example(decoder, example, example.message.clone()).unwrap_or_else(|error| {
                    panic!("{} failed strict Rust dispatch: {error:?}", example.name)
                });
            serde_json::to_value(request).unwrap()
        }
        "ntf" if example.reference.starts_with(AGENTS) => {
            let report = decoder
                .decode_report(example.message.clone())
                .unwrap_or_else(|| panic!("{} failed strict Rust report decoding", example.name));
            serde_json::to_value(report).unwrap()
        }
        "ntf" => {
            let notification = decoder
                .decode_notification(example.message.clone())
                .unwrap_or_else(|| {
                    panic!("{} failed strict Rust notification decoding", example.name)
                });
            serde_json::to_value(notification).unwrap()
        }
        "res" if example.reference == ERROR_V1 => round_trip::<Failure<ErrorCode>>(example),
        "res" if example.message["ok"] == true => response(example),
        "evt" if example.message.get("stream").is_some() => round_trip::<StreamEvent>(example),
        "evt" if example.message.get("ev").is_some() => round_trip::<SubscriptionEvent>(example),
        "evt" => round_trip::<SubscriptionNotice>(example),
        _ => round_trip::<Frame>(example),
    }
}

fn strict_ref(example: &Example) -> Option<&str> {
    match example.message["t"].as_str().unwrap() {
        "welcome" | "bye" => Some(&example.reference),
        "res" if example.message["ok"] == true || example.reference == ERROR_V1 => {
            Some(&example.reference)
        }
        "evt" if example.reference != ENVELOPE => Some(&example.reference),
        "evt" if example.message.get("stream").is_some() => {
            Some("events.schema.json#/$defs/stream_event")
        }
        "evt" if example.message.get("ev").is_some() => {
            Some("events.schema.json#/$defs/subscription_event")
        }
        "evt" => Some("events.schema.json#/$defs/events_lagged"),
        _ => None,
    }
}

fn submitted_key_request(example: &Example) -> bool {
    matches!(
        example.reference.as_str(),
        "accounts.schema.json#/$defs/key_add_request"
            | "accounts.schema.json#/$defs/key_replace_request"
    )
}

fn remove_extensions(example: &Example) -> Value {
    let mut expected = example.message.clone();
    // The fixtures below deliberately demonstrate accepting fields from a
    // future implementation. The typed encoders emit the protocol-1 fields.
    match example.name.as_str() {
        "hello from a newer client with a field the core ignores" => {
            assert!(expected.as_object_mut().unwrap().remove("locale").is_some());
        }
        "core.status response from a newer core with an extension field" => {
            assert!(
                expected["result"]
                    .as_object_mut()
                    .unwrap()
                    .remove("agents")
                    .is_some()
            );
        }
        "subscription event with an extension field" => {
            assert!(expected.as_object_mut().unwrap().remove("trace").is_some());
            assert!(
                expected["data"]["project"]
                    .as_object_mut()
                    .unwrap()
                    .remove("color")
                    .is_some()
            );
        }
        _ => {}
    }
    if submitted_key_request(example) {
        assert!(
            expected["args"]
                .as_object_mut()
                .unwrap()
                .remove("key")
                .is_some()
        );
    }
    expected
}

fn check_optional_args(
    example: &Example,
    registry: &SchemaRegistry,
    schema: SchemaIndex,
    decoder: &RequestDecoder,
) -> usize {
    let mut checked = 0;
    for property in example.message["args"].as_object().unwrap().keys() {
        let mut shortened = example.message.clone();
        shortened["args"].as_object_mut().unwrap().remove(property);
        if registry.compiled.validate(&shortened, schema).is_err() {
            continue;
        }

        let request = decode_example(decoder, example, shortened.clone()).unwrap_or_else(|error| {
            panic!(
                "{} failed strict Rust dispatch without args.{property}: {error:?}",
                example.name
            )
        });
        if submitted_key_request(example) {
            shortened["args"].as_object_mut().unwrap().remove("key");
        }
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            shortened,
            "{} changed during typed round-trip without args.{property}",
            example.name
        );
        checked += 1;
    }
    checked
}

#[test]
fn core_ipc_conformance() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/core-ipc");
    let mut schemas = Schemas::new();
    let mut examples = Vec::new();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let file = entry.file_name().into_string().unwrap();
        if file.ends_with(".schema.json") {
            schemas.insert(
                file,
                serde_json::from_slice(&fs::read(entry.path()).unwrap()).unwrap(),
            );
        } else if file.ends_with(".valid.json") || file.ends_with(".invalid.json") {
            let cases: Cases = serde_json::from_slice(&fs::read(entry.path()).unwrap()).unwrap();
            examples.push((file, cases.cases));
        }
    }
    examples.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(schemas.len(), 20);
    assert_eq!(examples.len(), 34);

    let mut open_registry = SchemaRegistry::new(&schemas);
    let mut strict_registry = SchemaRegistry::new(&strict_output_schemas(&schemas));
    let envelope = open_registry.compile(ENVELOPE);
    let decoder = RequestDecoder::new().unwrap();
    let mut covered = HashSet::new();
    let mut covered_invalid = HashSet::new();
    let (mut valid, mut invalid) = (0, 0);
    let mut optional_variants = 0;
    for (file, cases) in &examples {
        for example in cases {
            let schema = open_registry.compile(&example.reference);
            if file.ends_with(".invalid.json") {
                assert!(
                    open_registry
                        .compiled
                        .validate(&example.message, schema)
                        .is_err(),
                    "{} accepted invalid fixture {}",
                    example.reference,
                    example.name
                );
                if example.reference.ends_with("_request") {
                    assert!(
                        decode_example(&decoder, example, example.message.clone()).is_err(),
                        "Rust accepted {}",
                        example.name
                    );
                }
                if example.message["t"] == "ntf" {
                    assert!(
                        if example.reference.starts_with(AGENTS) {
                            decoder.decode_report(example.message.clone()).is_none()
                        } else {
                            decoder
                                .decode_notification(example.message.clone())
                                .is_none()
                        },
                        "Rust accepted {}",
                        example.name
                    );
                }
                covered_invalid.insert(example.reference.as_str());
                invalid += 1;
                continue;
            }

            open_registry.assert_valid(schema, &example.message, &example.name);
            if let Some(encoded) = local_models_value(example) {
                assert_eq!(
                    encoded, example.message,
                    "{} changed during typed round-trip",
                    example.name
                );
                covered.insert(example.reference.as_str());
                valid += 1;
                continue;
            }
            open_registry.assert_valid(
                envelope,
                &example.message,
                &format!("{} base envelope", example.name),
            );
            let open = round_trip::<Frame>(example);
            assert!(
                open_registry.compiled.validate(&open, envelope).is_ok(),
                "{} failed base envelope round-trip",
                example.name
            );
            let encoded = typed(example, &decoder);
            let expected = remove_extensions(example);
            if submitted_key_request(example) {
                let key = example.message["args"]["key"].as_str().unwrap();
                assert!(
                    !encoded.to_string().contains(key),
                    "{} encoded the submitted key",
                    example.name
                );
                let debug =
                    match decode_example(&decoder, example, example.message.clone()).unwrap() {
                        Request::AccountKeyAdd(call) => format!("{:?}", call.args),
                        Request::AccountKeyReplace(call) => format!("{:?}", call.args),
                        _ => panic!("{} did not decode as a key submission", example.name),
                    };
                assert!(
                    !debug.contains(key),
                    "{} exposed the submitted key in Debug",
                    example.name
                );
                let mut on_wire = encoded.clone();
                on_wire["args"]["key"] = json!(key);
                open_registry.assert_valid(
                    schema,
                    &on_wire,
                    &format!("{} encoded arguments", example.name),
                );
            } else {
                open_registry.assert_valid(schema, &encoded, &format!("{} encoded", example.name));
            }
            assert_eq!(
                encoded, expected,
                "{} changed during typed round-trip",
                example.name
            );
            if example.reference.ends_with("_request") {
                optional_variants += check_optional_args(example, &open_registry, schema, &decoder);
            }
            if let Some(reference) = strict_ref(example) {
                let strict = strict_registry.compile(reference);
                strict_registry.assert_valid(
                    strict,
                    &encoded,
                    &format!("{} strict encoded output", example.name),
                );
                if expected != example.message {
                    assert!(
                        strict_registry
                            .compiled
                            .validate(&example.message, strict)
                            .is_err(),
                        "strict output accepted the extension in {}",
                        example.name
                    );
                }
            }
            covered.insert(example.reference.as_str());
            valid += 1;
        }
    }

    for (file, schema) in &schemas {
        for (name, definition) in schema["$defs"].as_object().unwrap() {
            let operation = ["_request", "_response", "_ntf"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
                && file != ENVELOPE;
            let event = file == "events.schema.json" && definition.get("$ref").is_some();
            if operation || event {
                let reference = format!("{file}#/$defs/{name}");
                assert!(
                    covered.contains(reference.as_str()),
                    "no valid example for {reference}"
                );
                if matches!(
                    file.as_str(),
                    "accounts.schema.json" | "agents.schema.json" | "control.schema.json"
                ) || (event
                    && (name.starts_with("account_")
                        || name.starts_with("role_")
                        || name.starts_with("sprint_")
                        || name.starts_with("control_")))
                {
                    assert!(
                        covered_invalid.contains(reference.as_str()),
                        "no invalid example for {reference}"
                    );
                }
            }
        }
    }

    // Write to the actual stdout so CI sees the count on a successful libtest run.
    writeln!(
        io::stdout().lock(),
        "core_ipc_conformance: {} examples checked ({valid} valid, {invalid} invalid), {optional_variants} optional-argument variants checked",
        valid + invalid
    )
    .unwrap();
}

#[test]
fn decision_nine_dispatch() {
    let decoder = RequestDecoder::new().unwrap();
    let unknown =
        json!({"t": "req", "id": 7, "op": "agent.start", "args": {"role": "lead"}, "trace": "abc"});
    let error = decoder
        .decode(unknown)
        .err()
        .expect("unknown operation must fail lookup");
    assert_eq!(
        serde_json::to_value(error.response(44).unwrap()).unwrap(),
        json!({
            "t": "res", "id": 7, "ok": false, "ev": 44, "error": {
                "code": "unknown_op", "message": "agent.start is not in protocol 1",
                "retryable": false, "admitted": false, "details": {"op": "agent.start"}
            }
        })
    );

    let known = json!({"t": "req", "id": 8, "op": "core.status", "args": {}, "trace": "abc"});
    assert!(matches!(
        decoder.decode(known),
        Err(DecodeError::InvalidArgument { id: 8, .. })
    ));

    let malformed = json!({"t": "req", "id": 9, "op": "agent..start", "args": {}});
    assert!(matches!(
        decoder.decode(malformed),
        Err(DecodeError::BadFrame)
    ));

    let reserved = json!({"t": "req", "id": 10, "op": "core.status", "args": {}, "approval": {"approval_id": "01a254c1-8b60-7105-8105-5eed00000105"}});
    assert_eq!(
        decoder.decode(reserved).err(),
        Some(DecodeError::InvalidArgument {
            id: 10,
            pointer: "/approval".to_owned()
        })
    );

    let notification = json!({"t": "ntf", "op": "agent.start", "args": {}});
    assert!(decoder.decode_notification(notification).is_none());
}

#[test]
fn schema_valid_request_rejected_by_rust_returns_internal() {
    let decoder = RequestDecoder::new().unwrap();
    // JSON Schema accepts 1.0 as an integer. Serde's u16 requires an integer token.
    let request = json!({
        "t": "req",
        "id": 40,
        "op": "terminal.close",
        "op_id": "01a254c1-8b60-710c-810c-5eed0000010c",
        "args": {
            "terminal_id": "01a254bc-f780-7006-8006-5eed00000006",
            "grace_ms": 1.0
        }
    });
    let error = decoder
        .decode(request)
        .err()
        .expect("the Rust type requires an integer token");
    let response = serde_json::to_value(error.response(44).unwrap()).unwrap();
    let incident = response["error"]["details"]["incident"]
        .as_str()
        .expect("an internal error must carry an incident ID");
    assert!(!incident.is_empty());
    assert_eq!(
        response,
        json!({
            "t": "res", "id": 40, "ok": false, "ev": 44, "error": {
                "code": "internal", "message": "Failed to decode a schema-valid request",
                "retryable": false, "admitted": false, "details": {"incident": incident}
            }
        })
    );
}

mod accounts_registry;
#[path = "fixtures/agents.rs"]
mod agents_integration;
#[path = "fixtures/claude/question.rs"]
mod claude_answers;
mod service_helpers;

#[test]
fn session_examples_drive_the_service_dispatcher_and_its_strict_outputs() {
    use ade_core::{
        store::{
            Admission, Change, Completion, OperationProgress, OperationRequest, OperationScope,
            ProjectRecord, Store, hash_arguments,
        },
        wire::{
            common::{AuthScheme, Principal, PrincipalKind},
            projects::{ProjectOrigin, ProjectState},
            terminals::Survivors,
        },
    };
    use ade_platform::fake::{FakeConfig, platform};
    use uuid::Uuid;

    let root = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let project_id = "01a254bc-f780-7001-8001-5eed00000001";
    let (running, succeeded, interrupted) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let expired = "00000000-0000-7000-8000-000000000000";
    let worktree_args = json!({
        "worktree_id": "01a254bc-f780-7003-8003-5eed00000003", "delete_branch": true
    });
    let terminal_args = json!({"cwd": {"kind": "project", "project_id": project_id}});
    {
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let project_dir = root.path().join("project");
        let common_dir = project_dir.join(".git");
        std::fs::create_dir_all(&common_dir).unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let project = ProjectRecord {
            id: project_id.into(),
            key: "project".into(),
            name: "Project".into(),
            path: project_dir.to_str().unwrap().into(),
            canonical_path: platform.paths.canonicalize(&project_dir).unwrap(),
            file_id: platform.paths.file_id(&project_dir).unwrap(),
            common_dir: platform.paths.canonicalize(&common_dir).unwrap(),
            common_dir_file_id: platform.paths.file_id(&common_dir).unwrap(),
            default_branch: Some("main".into()),
            state: ProjectState::Ok,
            origin: ProjectOrigin::Local,
            added_at: now,
            updated_at: now,
            removed_at: None,
        };
        store.apply(&[Change::PutProject(&project)]).unwrap();
        for (id, op, phase, args) in [
            (running, "worktree.remove", "removing", &worktree_args),
            (succeeded, "worktree.remove", "done", &worktree_args),
            (interrupted, "terminal.create", "spawning", &terminal_args),
        ] {
            let request = OperationRequest {
                op_id: id,
                op: op.into(),
                args_hash: hash_arguments(args.as_object().unwrap()).unwrap(),
                target: None,
                scope: OperationScope::default(),
                principal: Principal {
                    kind: PrincipalKind::Owner,
                    via: AuthScheme::Peer,
                    role_id: None,
                    project_id: None,
                    generation: None,
                    device_id: None,
                    set: None,
                    session: None,
                },
                core_instance: Uuid::now_v7().to_string(),
            };
            let progress = OperationProgress {
                phase: Some(phase.into()),
                plan: None,
                trees: Vec::new(),
                unit_kind: None,
                survivors: Survivors::None,
            };
            assert_eq!(
                store.admit(&request, &progress, now, &[]).unwrap(),
                Admission::Admitted
            );
            if id == succeeded {
                store
                    .update_operation(
                        id,
                        &progress,
                        Some(&Completion::Succeeded(Default::default())),
                        now,
                        &[],
                    )
                    .unwrap();
            }
        }
    }

    let mut core = service_helpers::Core::start(platform, machine.another_instance());
    let mut control = core.connect();
    let welcome = core.greet(&mut *control);
    let ready = core.wait_initialized(&mut *control);
    assert_eq!(ready["result"]["core"]["state"], "ready");
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/core-ipc");
    let schemas: Schemas = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter_map(|entry| {
            let file = entry.file_name().into_string().unwrap();
            file.ends_with(".schema.json").then(|| {
                (
                    file,
                    serde_json::from_slice(&fs::read(entry.path()).unwrap()).unwrap(),
                )
            })
        })
        .collect();
    let mut outputs = SchemaRegistry::new(&strict_output_schemas(&schemas));
    let ready_ref = outputs.compile("session.schema.json#/$defs/status_response");
    outputs.assert_valid(ready_ref, &ready, "live core.status");
    {
        let mut subscriber = core.connect();
        core.greet(&mut *subscriber);
        let snapshot = core.request(
            &mut *subscriber,
            100,
            "events.subscribe",
            json!({"topics": ["projects"], "snapshot": true}),
        );
        let snapshot_ref = outputs.compile("session.schema.json#/$defs/subscribe_response");
        outputs.assert_valid(snapshot_ref, &snapshot, "live project snapshot");
        let project = &snapshot["result"]["snapshot"]["projects"][0];
        assert_eq!(project["id"], project_id);
        assert_eq!(project["origin"], json!({"kind": "local"}));
    }
    let valid: Cases = serde_json::from_str(include_str!(
        "../../../contracts/core-ipc/session.valid.json"
    ))
    .unwrap();
    let invalid: Cases = serde_json::from_str(include_str!(
        "../../../contracts/core-ipc/session.invalid.json"
    ))
    .unwrap();

    let greet_session = |core: &service_helpers::Core, socket: &mut dyn ade_platform::IpcStream| {
        let mut greeting = service_helpers::hello();
        greeting["features"] = json!(["window_close"]);
        core.write(socket, &greeting);
        let reply = core.read(socket);
        assert_eq!(reply["features"], greeting["features"], "{reply}");
    };

    for example in valid.cases {
        let mut request = example.message;
        if request["t"] == "hello" {
            if request["auth"]["scheme"] != "loopback-token" {
                let mut socket = core.connect();
                core.write(&mut *socket, &request);
                let reply = core.read(&mut *socket);
                let schema = outputs.compile("session.schema.json#/$defs/welcome");
                outputs.assert_valid(schema, &reply, &example.name);
                assert_eq!(reply["features"], json!([]));
            }
            continue;
        }
        if request["t"] == "res" {
            let (call, code) = match example.name.as_str() {
                "operation.get response, running with a phase" => (
                    json!({"t":"req","id":6,"op":"operation.get","args":{"op_id":running}}),
                    None,
                ),
                "operation.get response, succeeded" => (
                    json!({"t":"req","id":6,"op":"operation.get","args":{"op_id":succeeded}}),
                    None,
                ),
                "operation.get response, failed by interruption" => (
                    json!({"t":"req","id":6,"op":"operation.get","args":{"op_id":interrupted}}),
                    None,
                ),
                "operation.get for an expired id" => (
                    json!({"t":"req","id":6,"op":"operation.get","args":{"op_id":expired}}),
                    Some("op_id_expired"),
                ),
                "op_in_progress for a retried op_id" => (
                    json!({"t":"req","id":10,"op":"worktree.remove","op_id":running,"args":worktree_args}),
                    Some("op_in_progress"),
                ),
                "interrupted, admitted" => (
                    json!({"t":"req","id":11,"op":"terminal.create","op_id":interrupted,"args":terminal_args}),
                    Some("interrupted"),
                ),
                _ => continue,
            };
            core.write(&mut *control, &call);
            let reply = core.read(&mut *control);
            let schema = outputs.compile(&example.reference);
            outputs.assert_valid(schema, &reply, &example.name);
            assert_eq!(reply["id"], call["id"], "{}", example.name);
            if let Some(code) = code {
                assert_eq!(reply["error"]["code"], code, "{}", example.name);
                assert_eq!(reply["error"]["admitted"], request["error"]["admitted"]);
            } else {
                let operation = &reply["result"]["operation"];
                assert_eq!(operation["op_id"], call["args"]["op_id"]);
                assert_eq!(
                    operation["state"], request["result"]["operation"]["state"],
                    "{}",
                    example.name
                );
            }
            continue;
        }
        if request["t"] != "req" {
            continue;
        }
        let mut socket = core.connect();
        greet_session(&core, &mut *socket);
        let op = request["op"].as_str().unwrap().to_string();
        let mut expected_error = None;
        match op.as_str() {
            "core.status" if request.get("trace").is_some() => {
                expected_error = Some("invalid_argument")
            }
            "core.prepare_window_close" => request["op_id"] = json!(uuid::Uuid::now_v7()),
            "core.set_projects_root" => {
                let folder = root.path().join("new-projects-root");
                fs::create_dir(&folder).unwrap();
                request["args"]["path"] = json!(folder);
            }
            "events.subscribe" if request["args"].get("cursor").is_some() => {
                // Supply the live epoch and head. The fixture's project id is
                // present in the store and the protocol returns this exact cursor.
                request["args"]["cursor"] =
                    json!({"epoch": welcome["core"]["instance_id"], "ev": ready["ev"]});
            }
            "events.unsubscribe" => {
                let subscribed = core.request(
                    &mut *socket,
                    90,
                    "events.subscribe",
                    json!({"topics": ["core"]}),
                );
                assert_eq!(subscribed["result"]["sub"], request["args"]["sub"]);
            }
            "operation.get" => {
                request["args"]["op_id"] = json!(uuid::Uuid::now_v7());
                expected_error = Some("not_found");
            }
            "agent.start" => expected_error = Some("unknown_op"),
            _ => {}
        }
        core.write(&mut *socket, &request);
        let reply = core.read(&mut *socket);
        assert_eq!(reply["id"], request["id"], "{}", example.name);
        if let Some(code) = expected_error {
            let schema = outputs.compile(ERROR_V1);
            outputs.assert_valid(schema, &reply, &example.name);
            assert_eq!(reply["error"]["code"], code, "{}", example.name);
        } else {
            let response_ref = example.reference.replace("_request", "_response");
            let schema = outputs.compile(&response_ref);
            outputs.assert_valid(schema, &reply, &example.name);
            assert_eq!(reply["ok"], true, "{}", example.name);
            if request["args"].get("cursor").is_some() {
                assert_eq!(
                    reply["result"]["cursor"], request["args"]["cursor"],
                    "{}",
                    example.name
                );
            }
        }
    }

    for example in invalid.cases {
        let request = example.message;
        if request["t"] != "hello" && request["t"] != "req" {
            continue;
        }
        let mut socket = core.connect();
        if request["t"] == "req" {
            greet_session(&core, &mut *socket);
        }
        core.write(&mut *socket, &request);
        let reply = core.read(&mut *socket);
        if request["t"] == "hello" || example.reference.ends_with("/request_base") {
            let schema = outputs.compile("session.schema.json#/$defs/bye");
            outputs.assert_valid(schema, &reply, &example.name);
            assert_eq!(reply["code"], "bad_frame", "{}", example.name);
        } else {
            let schema = outputs.compile(ERROR_V1);
            outputs.assert_valid(schema, &reply, &example.name);
            assert_eq!(reply["id"], request["id"], "{}", example.name);
            assert_eq!(
                reply["error"]["code"], "invalid_argument",
                "{}",
                example.name
            );
        }
    }

    let mut subscriber = core.connect();
    core.greet(&mut *subscriber);
    let subscribed = core.request(
        &mut *subscriber,
        1,
        "events.subscribe",
        json!({"topics": ["core"], "snapshot": true}),
    );
    core.write(
        &mut *subscriber,
        &json!({"t": "req", "id": 2, "op": "core.reload_environment", "args": {}}),
    );
    let event = core.read(&mut *subscriber);
    let event_ref = outputs.compile("events.schema.json#/$defs/core_updated");
    outputs.assert_valid(event_ref, &event, "live core.updated");
    assert_eq!(event["sub"], subscribed["result"]["sub"]);
    let reply = core.read(&mut *subscriber);
    assert_eq!(reply["id"], 2);
    assert_eq!(reply["ev"], event["ev"]);
    let bye = core.stop(&mut *control);
    let bye_ref = outputs.compile("session.schema.json#/$defs/bye");
    outputs.assert_valid(bye_ref, &bye, "live shutdown bye");
    assert_eq!(bye["code"], "shutting_down");
}
