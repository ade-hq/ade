use serde::{Deserialize, Serialize};

use super::{
    account_keys, accounts, agents, attachments,
    common::Uuid7,
    control,
    envelope::{Approval, RequestTag},
    lan, local_models, meetings, owner_pages, pick, projects, remote, search, session, settings,
    speech, sprints, strictness, tasks, telemetry, terminals, usage, worktrees,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyArgs {}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepareWindowCloseArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restore: Option<bool>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call<A> {
    pub t: RequestTag,
    pub id: u32,
    pub args: A,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<Approval>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdempotentCall<A> {
    pub t: RequestTag,
    pub id: u32,
    pub op_id: Uuid7,
    pub args: A,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<Approval>,
}

// Keep schema selection and the typed operation discriminant together.
macro_rules! requests {
    ($($variant:ident($body:ty) => $op:literal, $file:literal, $schema:literal;)*) => {
        #[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(tag = "op")]
        pub enum Request {
            $(#[serde(rename = $op)] $variant($body),)*
        }

        impl Request {
            pub(crate) fn has_approval(&self) -> bool {
                self.approval_id().is_some()
            }

            pub(crate) fn approval_id(&self) -> Option<&str> {
                match self { $(Self::$variant(call) => call.approval.as_ref().map(|approval| approval.approval_id.as_str()),)* }
            }
        }

        pub(super) const REQUEST_SCHEMAS: &[(&str, &str)] = &[
            $(($op, concat!($file, ".schema.json#/$defs/", $schema)),)*
        ];
    };
}

requests! {
    ProjectMemoryPreview(Call<projects::MemoryScope>) => "project.memory_preview", "projects", "memory_preview_request";
    ProjectMemoryConfirm(Call<projects::MemoryConfirmArgs>) => "project.memory_confirm", "projects", "memory_confirm_request";
    ProjectBranches(Call<projects::BranchesArgs>) => "project.branches", "projects", "branches_request";
    ProjectBranchPrepare(Call<projects::PrepareBranchArgs>) => "project.branch.prepare", "projects", "branch_prepare_request";
    ProposalSubmit(IdempotentCall<owner_pages::Submit>) => "proposal.submit", "owner-pages", "submit_request";
    ProposalList(Call<owner_pages::ProposalList>) => "proposal.list", "owner-pages", "proposal_list_request";
    ProposalGet(Call<owner_pages::ProposalGet>) => "proposal.get", "owner-pages", "proposal_get_request";
    ProposalMediaRead(Call<owner_pages::MediaRead>) => "proposal.media.read", "owner-pages", "media_read_request";
    ProposalVerdict(IdempotentCall<owner_pages::Verdict>) => "proposal.verdict", "owner-pages", "verdict_request";
    DecisionAdd(IdempotentCall<owner_pages::DecisionAdd>) => "decision.add", "owner-pages", "decision_add_request";
    DecisionWithdraw(IdempotentCall<owner_pages::DecisionWithdraw>) => "decision.withdraw", "owner-pages", "decision_withdraw_request";
    DecisionList(Call<owner_pages::DecisionList>) => "decision.list", "owner-pages", "decision_list_request";
    OwnerPagesImportPreview(Call<owner_pages::ImportPreview>) => "owner_pages.import_preview", "owner-pages", "import_preview_request";
    OwnerPagesImportConfirm(IdempotentCall<owner_pages::ImportSelection>) => "owner_pages.import_confirm", "owner-pages", "import_confirm_request";
    OwnerPagesImportCancel(Call<owner_pages::ImportSelection>) => "owner_pages.import_cancel", "owner-pages", "import_cancel_request";
    MeetingList(Call<meetings::ProjectArgs>) => "meeting.list", "meetings", "list_request";
    MeetingImport(Call<meetings::Import>) => "meeting.import", "meetings", "import_request";
    MeetingGet(Call<meetings::Selection>) => "meeting.get", "meetings", "get_request";
    MeetingCancel(Call<meetings::Selection>) => "meeting.cancel", "meetings", "cancel_request";
    MeetingDelete(Call<meetings::Remove>) => "meeting.delete", "meetings", "delete_request";
    MeetingEdit(Call<meetings::Edit>) => "meeting.edit", "meetings", "edit_request";
    ControlContext(Call<EmptyArgs>) => "control.context", "control", "context_request";
    ControlApprovalWait(Call<control::ApprovalWaitArgs>) => "control.approval.wait", "control", "approval_wait_request";
    ControlApprovalList(Call<control::ApprovalListArgs>) => "control.approval.list", "control", "approval_list_request";
    ControlApprovalDecide(Call<control::ApprovalDecideArgs>) => "control.approval.decide", "control", "approval_decide_request";
    ControlOverageList(Call<control::OverageListArgs>) => "control.overage.list", "control", "overage_list_request";
    ControlOverageSet(Call<control::OverageSetArgs>) => "control.overage.set", "control", "overage_set_request";
    ControlSessionOpen(Call<control::SessionOpenArgs>) => "control.session.open", "control", "session_open_request";
    ControlSessionList(Call<EmptyArgs>) => "control.session.list", "control", "session_list_request";
    ControlSessionEnd(Call<control::SessionEndArgs>) => "control.session.end", "control", "session_end_request";
    RoleSetSandbox(Call<agents::SetSandboxArgs>) => "role.set_sandbox", "agents", "role_set_sandbox_request";
    RoleSetProfile(Call<agents::SetProfileArgs>) => "role.set_profile", "agents", "role_set_profile_request";
    RoleApplyPermissionDefault(Call<agents::ApplyPermissionDefaultArgs>) => "role.apply_permission_default", "agents", "role_apply_permission_default_request";
    RoleSetControl(Call<control::SetControlArgs>) => "role.set_control", "control", "role_set_control_request";
    AdapterCompactionContext(Call<control::CompactionContextArgs>) => "adapter.compaction_context", "control", "adapter_compaction_context_request";
    AdapterPromptContext(Call<agents::PromptContextArgs>) => "adapter.prompt_context", "agents", "adapter_prompt_context_request";
    AdapterStopContext(Call<agents::PromptContextArgs>) => "adapter.stop_context", "agents", "adapter_stop_context_request";
    RoleKeep(Call<control::KeepArgs>) => "role.keep", "control", "role_keep_request";
    RoleReap(Call<control::ReapArgs>) => "role.reap", "control", "role_reap_request";
    ProjectSetAgentMode(Call<control::SetAgentModeArgs>) => "project.set_agent_mode", "control", "project_set_agent_mode_request";
    TerminalRead(Call<control::ReadArgs>) => "terminal.read", "control", "terminal_read_request";
    TerminalSend(IdempotentCall<control::SendArgs>) => "terminal.send", "control", "terminal_send_request";
    TerminalWait(Call<control::WaitArgs>) => "terminal.wait", "control", "terminal_wait_request";
    AccountDetect(Call<accounts::DetectArgs>) => "account.detect", "accounts", "detect_request";
    AccountProbeHome(Call<accounts::ProbeHomeArgs>) => "account.probe_home", "accounts", "probe_home_request";
    AccountList(Call<accounts::ListArgs>) => "account.list", "accounts", "list_request";
    AccountRegister(IdempotentCall<accounts::RegisterArgs>) => "account.register", "accounts", "register_request";
    AccountProfileReview(Call<accounts::AccountIdArgs>) => "account.profile.review", "accounts", "profile_review_request";
    AccountProfileConfirm(IdempotentCall<accounts::ProfileConfirmArgs>) => "account.profile.confirm", "accounts", "profile_confirm_request";
    AccountProfileCancel(Call<accounts::ProfileCancelArgs>) => "account.profile.cancel", "accounts", "profile_cancel_request";
    AccountImportPreview(Call<accounts::ImportPreviewArgs>) => "account.import.preview", "accounts", "import_preview_request";
    AccountImportConfirm(Call<accounts::ImportTokenArgs>) => "account.import.confirm", "accounts", "import_confirm_request";
    AccountImportCancel(Call<accounts::ImportTokenArgs>) => "account.import.cancel", "accounts", "import_cancel_request";
    AccountOwnSkillsGet(Call<EmptyArgs>) => "account.own_skills.get", "accounts", "own_skills_get_request";
    AccountOwnSkillsPreview(Call<accounts::OwnSkillsPreviewArgs>) => "account.own_skills.preview", "accounts", "own_skills_preview_request";
    AccountOwnSkillsSet(Call<accounts::OwnSkillsSetArgs>) => "account.own_skills.set", "accounts", "own_skills_set_request";
    AccountCreate(IdempotentCall<accounts::CreateArgs>) => "account.create", "accounts", "create_request";
    AccountKeyAdd(IdempotentCall<account_keys::KeyAddArgs>) => "account.key_add", "accounts", "key_add_request";
    AccountKeyCheck(Call<accounts::AccountIdArgs>) => "account.key_check", "accounts", "key_check_request";
    AccountKeyReplace(IdempotentCall<account_keys::KeyReplaceArgs>) => "account.key_replace", "accounts", "key_replace_request";
    AccountKeyRemove(IdempotentCall<accounts::AccountIdArgs>) => "account.key_remove", "accounts", "key_remove_request";
    AccountKeyCleanup(Call<session::OperationGetArgs>) => "account.key_cleanup", "accounts", "key_cleanup_request";
    AccountSpendingSet(IdempotentCall<accounts::AccountSpendingSetArgs>) => "account.spending_set", "accounts", "spending_set_request";
    AccountUpdate(Call<accounts::UpdateArgs>) => "account.update", "accounts", "update_request";
    AccountGeneratorGet(Call<accounts::GeneratorGetArgs>) => "account.generator.get", "accounts", "generator_get_request";
    AccountGeneratorPreview(Call<accounts::GeneratorPreviewArgs>) => "account.generator.preview", "accounts", "generator_preview_request";
    AccountGeneratorLayer(Call<accounts::GeneratorLayerArgs>) => "account.generator.layer", "accounts", "generator_layer_request";
    AccountSetDefault(Call<accounts::AccountIdArgs>) => "account.set_default", "accounts", "set_default_request";
    AccountRemove(IdempotentCall<accounts::AccountIdArgs>) => "account.remove", "accounts", "remove_request";
    AccountCheckSignIn(Call<accounts::CheckSignInArgs>) => "account.check_sign_in", "accounts", "check_sign_in_request";
    AccountPaceSet(Call<accounts::PaceSetArgs>) => "account.pace.set", "accounts", "pace_set_request";
    AccountReadLimits(Call<accounts::AccountIdArgs>) => "account.read_limits", "accounts", "read_limits_request";
    AccountQwenConsoleReport(Call<accounts::QwenConsoleArgs>) => "account.qwen_console_report", "accounts", "qwen_console_report_request";
    AccountSignIn(IdempotentCall<accounts::AccountIdArgs>) => "account.sign_in", "accounts", "sign_in_request";
    AccountModelOptions(Call<accounts::ModelOptionsArgs>) => "account.model_options", "accounts", "model_options_request";
    AccountModelOptionsRefresh(Call<accounts::ModelOptionsRefreshArgs>) => "account.model_options_refresh", "accounts", "model_options_refresh_request";
    AccountResolve(Call<accounts::ResolveArgs>) => "account.resolve", "accounts", "resolve_request";
    AccountProjectGet(Call<accounts::AccountProjectGetArgs>) => "account.project.get", "accounts", "project_get_request";
    AccountProjectSet(Call<accounts::AccountProjectSettings>) => "account.project.set", "accounts", "project_set_request";
    AccountLimitPolicyGet(Call<crate::accounts::limit_policy::GetArgs>) => "account.limit_policy.get", "accounts", "limit_policy_get_request";
    AccountLimitPolicySet(Call<crate::accounts::limit_policy::SetArgs>) => "account.limit_policy.set", "accounts", "limit_policy_set_request";
    AccountPlanGet(Call<accounts::AccountPlanGetArgs>) => "account.plan.get", "accounts", "plan_get_request";
    AccountPlanSet(Call<accounts::AccountPlanSetArgs>) => "account.plan.set", "accounts", "plan_set_request";
    AccountPlanPreview(Call<accounts::AccountPlanPreviewArgs>) => "account.plan.preview", "accounts", "plan_preview_request";
    AccountMove(IdempotentCall<accounts::MoveArgs>) => "account.move", "accounts", "move_request";
    AccountMoveGet(Call<accounts::MoveGetArgs>) => "account.move.get", "accounts", "move_get_request";
    AccountMovePreview(Call<accounts::MovePreviewArgs>) => "account.move.preview", "accounts", "move_preview_request";
    AccountInstall(IdempotentCall<accounts::InstallArgs>) => "account.install", "accounts", "install_request";
    AccountInstallGet(Call<accounts::InstallGetArgs>) => "account.install.get", "accounts", "install_get_request";
    AccountClientIcons(Call<EmptyArgs>) => "account.client_icons", "accounts", "client_icons_request";
    AccountProjectionGet(Call<accounts::AccountIdArgs>) => "account.projection.get", "accounts", "projection_get_request";
    AccountProjectionApply(Call<accounts::AccountIdArgs>) => "account.projection.apply", "accounts", "projection_apply_request";
    AccountProjectionRollback(Call<accounts::ProjectionRollbackArgs>) => "account.projection.rollback", "accounts", "projection_rollback_request";
    AccountProjectionResolve(Call<accounts::ProjectionResolveArgs>) => "account.projection.resolve", "accounts", "projection_resolve_request";
    AgentStart(Box<IdempotentCall<agents::StartArgs>>) => "agent.start", "agents", "start_request";
    CodexTaskStarts(Call<EmptyArgs>) => "agent.codex_task_starts", "agents", "codex_task_starts_request";
    CodexTaskSetup(IdempotentCall<agents::CodexTaskSetupArgs>) => "agent.codex_task_setup", "agents", "codex_task_setup_request";
    CodexTaskStartAction(Call<agents::CodexTaskStartActionArgs>) => "agent.codex_task_start_action", "agents", "codex_task_start_action_request";
    AgentRelaunch(IdempotentCall<agents::RelaunchArgs>) => "agent.relaunch", "agents", "relaunch_request";
    AgentRefusedStartGet(Call<agents::RefusalIdArgs>) => "agent.refused_start.get", "agents", "refused_start_get_request";
    AgentRefusedStartDismiss(Call<agents::RefusalIdArgs>) => "agent.refused_start.dismiss", "agents", "refused_start_dismiss_request";
    AgentStop(IdempotentCall<agents::StopArgs>) => "agent.stop", "agents", "stop_request";
    AgentUsage(Call<agents::UsageArgs>) => "agent.usage", "agents", "usage_request";
    AgentLocalModels(Call<agents::LocalModelsArgs>) => "agent.local_models", "agents", "local_models_request";
    AgentClientPrompts(Call<agents::ClientPromptsArgs>) => "agent.client_prompts", "agents", "client_prompts_request";
    AgentQuestion(Call<agents::QuestionArgs>) => "agent.question", "agents", "question_request";
    AgentAnswer(Call<agents::AnswerArgs>) => "agent.answer", "agents", "answer_request";
    AgentGoOn(Call<agents::GoOnArgs>) => "agent.go_on", "agents", "go_on_request";
    DialogueTurn(Call<agents::DialogueTurnArgs>) => "dialogue.turn", "agents", "dialogue_turn_request";
    DialogueRead(Call<agents::DialogueReadArgs>) => "dialogue.read", "agents", "dialogue_read_request";
    SpeechState(Call<EmptyArgs>) => "speech.state", "speech", "state_request";
    SpeechDownload(Call<speech::Download>) => "speech.download", "speech", "download_request";
    SpeechCancelDownload(Call<speech::Voice>) => "speech.cancel_download", "speech", "cancel_download_request";
    SpeechDelete(Call<speech::Voice>) => "speech.delete", "speech", "delete_request";
    SpeechSpeak(Call<speech::Speak>) => "speech.speak", "speech", "speak_request";
    SpeechNext(Call<speech::JobArgs>) => "speech.next", "speech", "next_request";
    SpeechStop(Call<speech::JobArgs>) => "speech.stop", "speech", "stop_request";
    DialogueConfigureCodex(Call<agents::ConfigureCodexArgs>) => "dialogue.configure_codex", "agents", "dialogue_configure_codex_request";
    AgentHandoverPack(Call<agents::HandoverPackArgs>) => "agent.handover_pack", "agents", "handover_pack_request";
    AgentHandoverConfirm(IdempotentCall<agents::HandoverConfirmArgs>) => "agent.handover_confirm", "agents", "handover_confirm_request";
    RoleList(Call<agents::RoleListArgs>) => "role.list", "agents", "role_list_request";
    RoleRemove(IdempotentCall<agents::RoleRemoveArgs>) => "role.remove", "agents", "role_remove_request";
    RoleRecoverySet(Call<agents::RecoverySetArgs>) => "role.recovery.set", "agents", "role_recovery_set_request";
    RoleRecoveryHistory(Call<agents::RecoveryHistoryArgs>) => "role.recovery.history", "agents", "role_recovery_history_request";
    TaskList(Call<tasks::TaskListArgs>) => "task.list", "tasks", "task_list_request";
    TaskGet(Call<tasks::TaskGetArgs>) => "task.get", "tasks", "task_get_request";
    TaskDiff(Call<tasks::TaskDiffArgs>) => "task.diff", "tasks", "task_diff_request";
    TaskEvents(Call<tasks::TaskEventsArgs>) => "task.events", "tasks", "task_events_request";
    TaskReport(Call<tasks::TaskReportArgs>) => "task.report", "tasks", "task_report_request";
    TaskCreate(IdempotentCall<tasks::TaskCreateArgs>) => "task.create", "tasks", "task_create_request";
    TaskUpdate(IdempotentCall<tasks::TaskUpdateArgs>) => "task.update", "tasks", "task_update_request";
    TaskComment(IdempotentCall<tasks::TaskCommentArgs>) => "task.comment", "tasks", "task_comment_request";
    TaskArchive(IdempotentCall<tasks::TaskArchiveArgs>) => "task.archive", "tasks", "task_archive_request";
    SprintList(Call<sprints::SprintListArgs>) => "sprint.list", "tasks", "sprint_list_request";
    SprintGet(Call<sprints::SprintIdArgs>) => "sprint.get", "tasks", "sprint_get_request";
    SprintCreate(IdempotentCall<sprints::SprintCreateArgs>) => "sprint.create", "tasks", "sprint_create_request";
    SprintUpdate(IdempotentCall<sprints::SprintUpdateArgs>) => "sprint.update", "tasks", "sprint_update_request";
    SprintStart(IdempotentCall<sprints::SprintIdArgs>) => "sprint.start", "tasks", "sprint_start_request";
    SprintPreview(Call<sprints::SprintPreviewArgs>) => "sprint.preview", "tasks", "sprint_preview_request";
    SprintComplete(IdempotentCall<sprints::SprintCompleteArgs>) => "sprint.complete", "tasks", "sprint_complete_request";
    TaskDispatch(IdempotentCall<tasks::TaskDispatchArgs>) => "task.dispatch", "tasks", "task_dispatch_request";
    TaskReturn(IdempotentCall<tasks::TaskReturnArgs>) => "task.return", "tasks", "task_return_request";
    TaskRecall(IdempotentCall<tasks::TaskRecallArgs>) => "task.recall", "tasks", "task_recall_request";
    TaskReassign(IdempotentCall<tasks::TaskReassignArgs>) => "task.reassign", "tasks", "task_reassign_request";
    TaskClose(IdempotentCall<tasks::TaskCloseArgs>) => "task.close", "tasks", "task_close_request";
    TaskReopen(IdempotentCall<tasks::TaskReopenArgs>) => "task.reopen", "tasks", "task_reopen_request";
    TaskNotDoneSeen(IdempotentCall<tasks::TaskNotDoneSeenArgs>) => "task.not_done.seen", "tasks", "task_not_done_seen_request";
    TaskPolicyGet(Call<tasks::TaskPolicyGetArgs>) => "task.policy.get", "tasks", "task_policy_get_request";
    TaskPolicySet(Call<tasks::TaskPolicySetArgs>) => "task.policy.set", "tasks", "task_policy_set_request";
    StrictnessGet(Call<strictness::StrictnessGetArgs>) => "strictness.get", "tasks", "strictness_get_request";
    StrictnessSet(IdempotentCall<strictness::StrictnessSetArgs>) => "strictness.set", "tasks", "strictness_set_request";
    MailSend(IdempotentCall<tasks::MailSendArgs>) => "mail.send", "tasks", "mail_send_request";
    MailInbox(Call<tasks::MailInboxArgs>) => "mail.inbox", "tasks", "mail_inbox_request";
    MailAck(Call<tasks::MailAckArgs>) => "mail.ack", "tasks", "mail_ack_request";
    MailList(Call<tasks::MailListArgs>) => "mail.list", "tasks", "mail_list_request";
    EventWait(Call<tasks::EventWaitArgs>) => "event.wait", "tasks", "event_wait_request";
    ReviewSubmit(IdempotentCall<tasks::ReviewSubmitArgs>) => "review.submit", "tasks", "review_submit_request";
    ReviewResolve(Call<tasks::ReviewResolveArgs>) => "review.resolve", "tasks", "review_resolve_request";
    ReviewVerifyFix(IdempotentCall<tasks::ReviewVerifyFixArgs>) => "review.verify_fix", "tasks", "review_verify_fix_request";
    ReviewAllowSameMaker(IdempotentCall<tasks::ReviewAllowSameMakerArgs>) => "review.allow_same_maker", "tasks", "review_allow_same_maker_request";
    MergeCheck(Call<tasks::MergeCheckArgs>) => "merge.check", "tasks", "merge_check_request";
    MergeApprove(IdempotentCall<tasks::MergeApproveArgs>) => "merge.approve", "tasks", "merge_approve_request";
    MergeRecord(IdempotentCall<tasks::MergeRecordArgs>) => "merge.record", "tasks", "merge_record_request";
    UsageLimits(Call<usage::UsageLimitsArgs>) => "usage.limits", "usage", "limits_request";
    UsageLimitsWatch(Call<usage::UsageLimitsWatchArgs>) => "usage.limits.watch", "usage", "limits_watch_request";
    UsageSpend(Call<usage::UsageSpendArgs>) => "usage.spend", "usage", "spend_request";
    UsageModels(Call<usage::UsageModelsArgs>) => "usage.models", "usage", "models_request";
    LocalModelsGet(Call<EmptyArgs>) => "local_models.get", "local_models", "get_request";
    LocalModelsAction(Call<local_models::Action>) => "local_models.action", "local_models", "action_request";
    SearchQuery(Call<search::QueryArgs>) => "search.query", "search", "query_request";
    CoreStatus(Call<EmptyArgs>) => "core.status", "session", "status_request";
    CoreAutostart(Call<EmptyArgs>) => "core.autostart", "session", "autostart_request";
    CoreSetAutostart(Call<session::SetAutostartArgs>) => "core.set_autostart", "session", "set_autostart_request";
    CoreSetCloseBehavior(Call<session::SetCloseBehaviorArgs>) => "core.set_close_behavior", "session", "set_close_behavior_request";
    CorePrepareWindowClose(IdempotentCall<PrepareWindowCloseArgs>) => "core.prepare_window_close", "session", "prepare_window_close_request";
    CoreCancelWindowClose(Call<EmptyArgs>) => "core.cancel_window_close", "session", "cancel_window_close_request";
    CoreDismissRestoreSummary(Call<EmptyArgs>) => "core.dismiss_restore_summary", "session", "dismiss_restore_summary_request";
    CoreSetProjectsRoot(Call<session::SetProjectsRootArgs>) => "core.set_projects_root", "session", "set_projects_root_request";
    CoreSetFolderTrust(Call<session::SetFolderTrustArgs>) => "core.set_folder_trust", "session", "set_folder_trust_request";
    SettingsList(Call<EmptyArgs>) => "settings.list", "session", "settings_list_request";
    SettingsGet(Call<settings::SettingArgs>) => "settings.get", "session", "settings_get_request";
    SettingsSet(Call<settings::SetArgs>) => "settings.set", "session", "settings_set_request";
    SettingsReset(Call<settings::SettingArgs>) => "settings.reset", "session", "settings_reset_request";
    CoreReloadEnvironment(Call<EmptyArgs>) => "core.reload_environment", "session", "reload_env_request";
    EventsSubscribe(Call<session::SubscribeArgs>) => "events.subscribe", "session", "subscribe_request";
    EventsUnsubscribe(Call<session::UnsubscribeArgs>) => "events.unsubscribe", "session", "unsubscribe_request";
    OperationGet(Call<session::OperationGetArgs>) => "operation.get", "session", "operation_get_request";
    ProjectCi(Call<telemetry::ProjectCiArgs>) => "project.ci", "projects", "ci_request";
    ProjectList(Call<EmptyArgs>) => "project.list", "projects", "list_request";
    PickPolicyGet(Call<EmptyArgs>) => "pick.policy.get", "pick", "policy_get_request";
    PickPolicyReplace(IdempotentCall<pick::ReplaceArgs>) => "pick.policy.replace", "pick", "policy_replace_request";
    PickHoldList(Call<pick::HoldListArgs>) => "pick.hold.list", "pick", "hold_list_request";
    PickHoldSet(IdempotentCall<pick::HoldSetArgs>) => "pick.hold.set", "pick", "hold_set_request";
    PickHoldLift(IdempotentCall<pick::HoldLiftArgs>) => "pick.hold.lift", "pick", "hold_lift_request";
    PickExceptionRecord(IdempotentCall<pick::ExceptionArgs>) => "pick.exception.record", "pick", "exception_record_request";
    PickHistory(Call<pick::HistoryArgs>) => "pick.history", "pick", "history_request";
    ProjectRunShow(Call<super::project_run::ProjectArgs>) => "project.run.show", "projects", "run_show_request";
    ProjectRunSet(IdempotentCall<super::project_run::SetArgs>) => "project.run.set", "projects", "run_set_request";
    ProjectRunClear(IdempotentCall<super::project_run::ProjectArgs>) => "project.run.clear", "projects", "run_clear_request";
    ProjectRunStart(IdempotentCall<super::project_run::StartArgs>) => "project.run.start", "projects", "run_start_request";
    ProjectRunStop(IdempotentCall<super::project_run::StopArgs>) => "project.run.stop", "projects", "run_stop_request";
    ProjectAgentsStopAll(IdempotentCall<super::project_run::ProjectArgs>) => "project.agents.stop_all", "projects", "agents_stop_all_request";
    ProjectAgentsStartAll(IdempotentCall<super::project_run::ProjectArgs>) => "project.agents.start_all", "projects", "agents_start_all_request";
    ProjectRegister(IdempotentCall<projects::RegisterArgs>) => "project.register", "projects", "register_request";
    ProjectRemove(IdempotentCall<projects::RemoveArgs>) => "project.remove", "projects", "remove_request";
    ProjectPlan(Call<projects::PlanArgs>) => "project.plan", "projects", "plan_request";
    ProjectCreate(IdempotentCall<projects::CreateRequestArgs>) => "project.create", "projects", "create_request";
    ProjectCreateChooseAccount(IdempotentCall<projects::ChooseAccountArgs>) => "project.create_choose_account", "projects", "create_choose_account_request";
    ProjectCreateCancel(IdempotentCall<projects::CreationArgs>) => "project.create_cancel", "projects", "create_cancel_request";
    ProjectCreationDismiss(Call<projects::CreationArgs>) => "project.creation_dismiss", "projects", "creation_dismiss_request";
    SandboxCreate(IdempotentCall<EmptyArgs>) => "project.create_sandbox", "projects", "sandbox_create_request";
    SandboxRemove(IdempotentCall<projects::SandboxRemoveArgs>) => "project.remove_sandbox", "projects", "sandbox_remove_request";
    WorktreePin(Call<worktrees::PinArgs>) => "worktree.pin", "worktrees", "pin_request";
    WorktreeCleanupPlan(Call<worktrees::CleanupPlanArgs>) => "worktree.cleanup.plan", "worktrees", "cleanup_plan_request";
    WorktreeCleanupLog(Call<worktrees::CleanupLogArgs>) => "worktree.cleanup.log", "worktrees", "cleanup_log_request";
    WorktreeChanges(Call<worktrees::ChangesArgs>) => "worktree.changes", "worktrees", "changes_request";
    WorktreeCommits(Call<worktrees::CommitsArgs>) => "worktree.commits", "worktrees", "commits_request";
    WorktreeList(Call<worktrees::ListArgs>) => "worktree.list", "worktrees", "list_request";
    WorktreeCreate(IdempotentCall<worktrees::CreateArgs>) => "worktree.create", "worktrees", "create_request";
    WorktreeRemove(IdempotentCall<worktrees::RemoveArgs>) => "worktree.remove", "worktrees", "remove_request";
    TerminalList(Call<terminals::ListArgs>) => "terminal.list", "terminals", "list_request";
    TerminalCreate(IdempotentCall<terminals::CreateArgs>) => "terminal.create", "terminals", "create_request";
    TerminalAttach(Call<terminals::AttachArgs>) => "terminal.attach", "terminals", "attach_request";
    TerminalDetach(Call<terminals::DetachArgs>) => "terminal.detach", "terminals", "detach_request";
    TerminalInput(Call<terminals::InputArgs>) => "terminal.input", "terminals", "input_request";
    TerminalResize(Call<terminals::ResizeArgs>) => "terminal.resize", "terminals", "resize_request";
    TerminalSignal(Call<terminals::SignalArgs>) => "terminal.signal", "terminals", "signal_request";
    TerminalRename(Call<terminals::RenameArgs>) => "terminal.rename", "terminals", "rename_request";
    AttachmentPut(Call<attachments::Args>) => "attachment.put", "terminals", "attachment_put_request";
    TerminalFile(Call<terminals::FileArgs>) => "terminal.file", "terminals", "file_request";
    TerminalClose(IdempotentCall<terminals::CloseArgs>) => "terminal.close", "terminals", "close_request";
    TerminalRespawn(IdempotentCall<terminals::RespawnArgs>) => "terminal.respawn", "terminals", "respawn_request";
    LanStatus(Call<EmptyArgs>) => "lan.status", "lan", "status_request";
    LanConfigure(Call<lan::ConfigureArgs>) => "lan.configure", "lan", "configure_request";
    LanPairingCode(Call<EmptyArgs>) => "lan.pairing_code", "lan", "pairing_code_request";
    DeviceList(Call<EmptyArgs>) => "device.list", "lan", "device_list_request";
    DeviceRevoke(Call<lan::RevokeArgs>) => "device.revoke", "lan", "device_revoke_request";
    DevicePair(Call<lan::PairArgs>) => "device.pair", "lan", "device_pair_request";
    RemoteStatus(Call<EmptyArgs>) => "remote.status", "remote", "status_request";
    RemotePairingOffer(Call<EmptyArgs>) => "remote.pairing_offer", "remote", "pairing_offer_request";
    RemotePair(Call<remote::PairArgs>) => "remote.pair", "remote", "pair_request";
    NotificationsStatus(Call<EmptyArgs>) => "notifications.status", "session", "notifications_status_request";
    NotificationsConfigure(Call<session::NotificationChannels>) => "notifications.configure", "session", "notifications_configure_request";
    NotificationsConnectTelegram(Call<EmptyArgs>) => "notifications.connect_telegram", "session", "notifications_connect_telegram_request";
    NotificationsDisconnectTelegram(Call<EmptyArgs>) => "notifications.disconnect_telegram", "session", "notifications_disconnect_telegram_request";
}
