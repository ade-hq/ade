use serde_json::{Value, json};

use super::{autostart_result, error, internal, module_error, not_found, object};
use crate::{
    settings::{
        CLEANUP_DAYS, CLEANUP_MODE, CLEANUP_PROJECT_MODE, DOCUMENT_LANGUAGE,
        DOCUMENT_LANGUAGE_INHERIT, Definition, GPU_KEPT_FREE_WITH_SCREEN,
        GPU_KEPT_FREE_WITHOUT_SCREEN, PROJECT_DOCUMENT_LANGUAGE, REGISTRY, Scope, definition,
        kept_free_gib,
    },
    supervisor::{
        Service,
        settings::{DocumentLanguage, NEW_ROLES_PERMISSION},
    },
    wire::{
        JsonObject,
        common::{Error, ErrorCode, Principal, PrincipalKind},
        control::SetAgentModeArgs,
        settings::SettingResult,
    },
};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

impl Service {
    pub(super) fn settings_here(&self) -> Vec<Definition> {
        REGISTRY
            .iter()
            .map(|setting| self.setting_here(setting))
            .collect()
    }

    /// The setting as this computer takes it. No folder goes unasked where the system cannot tell
    /// which programs work in it (core-ipc 4.4.9).
    fn setting_here(&self, setting: &Definition) -> Definition {
        let of_the_mode = [CLEANUP_MODE, CLEANUP_PROJECT_MODE].contains(&setting.id.as_str());
        let programs = || self.platform.processes.processes_in(&self.projects_root());
        if of_the_mode && programs().is_none() {
            setting.without_not_yet()
        } else {
            setting.clone()
        }
    }

    pub(super) fn setting(
        &self,
        principal: &Principal,
        id: &str,
        project: Option<&str>,
        change: Option<SettingChange<'_>>,
    ) -> Result<JsonObject> {
        let setting = definition(id).ok_or_else(|| not_found("setting", id))?;
        let setting = &self.setting_here(setting);
        let op = match change {
            Some(SettingChange::Set(_)) => "settings.set",
            Some(SettingChange::Reset) => "settings.reset",
            None => "settings.get",
        };
        if setting.id.starts_with("compaction_") && principal.kind != PrincipalKind::Owner {
            return Err(crate::ipc::control::grants::denied(
                principal.set,
                op,
                "owner_only",
            ));
        }
        let project = self.setting_scope(principal, setting, project, op)?;
        if matches!(id, DOCUMENT_LANGUAGE | PROJECT_DOCUMENT_LANGUAGE) {
            if change.is_some()
                && !matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone)
            {
                return Err(crate::ipc::control::grants::denied(
                    principal.set,
                    op,
                    "owner_only",
                ));
            }
            let change = match change {
                None => None,
                Some(SettingChange::Set(value)) if !setting.accepts(value) => {
                    return Err(invalid_value(setting));
                }
                Some(SettingChange::Set(value))
                    if value.as_str() != Some(DOCUMENT_LANGUAGE_INHERIT) =>
                {
                    Some(Some(value.clone()))
                }
                Some(_) => Some(None),
            };
            let saved = self.document_language_preference(principal, id, project, change)?;
            return Ok(object(SettingResult {
                setting: setting.clone(),
                value: saved.map_or_else(
                    || DocumentLanguage::default_preference(setting.scope),
                    |value| json!(value),
                ),
                configured: saved.is_some(),
            }));
        }
        let value = match change {
            None => None,
            Some(change) => {
                if setting.guard == "ui_confirmation" {
                    return Err(error(
                        ErrorCode::PermissionDenied,
                        &format!(
                            "Manage this in {}",
                            setting.managed_in.as_deref().unwrap_or("Settings")
                        ),
                        false,
                        json!({"op": op, "id": id, "reason": "ui_confirmation_required"}),
                    ));
                }
                if setting.kind == "action" {
                    return Err(error(
                        ErrorCode::Unsupported,
                        &format!(
                            "Manage this in {}",
                            setting.managed_in.as_deref().unwrap_or("Settings")
                        ),
                        false,
                        json!({"what": id}),
                    ));
                }
                if let SettingChange::Set(value) = change
                    && !setting.accepts(value)
                    && let Some(not_yet) = setting.not_yet(value)
                {
                    return Err(error(
                        ErrorCode::InvalidArgument,
                        &not_yet.reason.en,
                        false,
                        json!({"pointer": "/args/value", "id": id, "reason": "not_yet_available"}),
                    ));
                }
                Some(match change {
                    SettingChange::Set(value) if setting.accepts(value) => value.clone(),
                    SettingChange::Set(_) => return Err(invalid_value(setting)),
                    SettingChange::Reset if id == "projects_root" => {
                        json!(self.platform.paths.projects_root_default())
                    }
                    SettingChange::Reset => setting.default.clone(),
                })
            }
        };
        let (value, configured) = self.setting_value(principal, setting, project, value)?;
        Ok(object(SettingResult {
            setting: setting.clone(),
            value,
            configured,
        }))
    }

    fn setting_scope<'a>(
        &self,
        principal: &'a Principal,
        setting: &Definition,
        project: Option<&'a str>,
        op: &str,
    ) -> Result<Option<&'a str>> {
        if setting.scope == Scope::App {
            return Ok(None);
        }
        let project = project.or(principal.project_id.as_deref()).ok_or_else(|| {
            error(
                ErrorCode::InvalidArgument,
                "This setting needs a project",
                false,
                json!({"pointer": "/args/project_id", "expected": "a project id"}),
            )
        })?;
        if (principal.kind == PrincipalKind::Cli && principal.project_id.is_none())
            || principal
                .project_id
                .as_deref()
                .is_some_and(|own| own != project)
        {
            return Err(error(
                ErrorCode::PermissionDenied,
                "This setting belongs to another project",
                false,
                json!({"op": op, "reason": "outside_scope"}),
            ));
        }
        let store = self.store_handle().ok_or_else(internal)?;
        if !store
            .lock()
            .map_err(|_| internal())?
            .project(project)
            .map_err(|_| internal())?
            .is_some_and(|row| row.removed_at.is_none())
        {
            return Err(not_found("project", project));
        }
        Ok(Some(project))
    }

    fn setting_value(
        &self,
        principal: &Principal,
        setting: &Definition,
        project: Option<&str>,
        change: Option<Value>,
    ) -> Result<(Value, bool)> {
        match setting.id.as_str() {
            "language"
            | "theme"
            | "terminal_screen_reader"
            | "terminal_option_as_meta"
            | "developer_mode"
            | "show_deploy" => {
                let preference = self.ui_preference(&setting.id, project, change)?;
                let configured = preference.is_some();
                Ok((
                    preference.unwrap_or_else(|| setting.default.clone()),
                    configured,
                ))
            }
            CLEANUP_MODE | CLEANUP_DAYS | CLEANUP_PROJECT_MODE => {
                let saved = self.ui_preference(&setting.id, project, change)?;
                let configured = saved.is_some();
                Ok((saved.unwrap_or_else(|| setting.default.clone()), configured))
            }
            // The kept-free values live with the other preferences and answer as a launch reads
            // them, so the section shows what the next launch takes (local-engines.md 11.4).
            GPU_KEPT_FREE_WITH_SCREEN | GPU_KEPT_FREE_WITHOUT_SCREEN => {
                let paths = self.platform.paths.as_ref();
                if change.is_some() {
                    // A write over a file that cannot be read would lose the other preferences.
                    kept_free_gib(paths, &setting.id).map_err(|_| preferences_unreadable())?;
                    self.ui_preference(&setting.id, project, change)?;
                }
                let saved =
                    kept_free_gib(paths, &setting.id).map_err(|_| preferences_unreadable())?;
                Ok((
                    saved.map_or_else(|| setting.default.clone(), |gib| json!(gib)),
                    saved.is_some(),
                ))
            }
            "start_at_login" => {
                let result = match change {
                    Some(value) => self
                        .platform
                        .lifetime
                        .set_autostart(as_bool(&value), ade_platform::IfCoreRunning::Keep),
                    None => self.platform.lifetime.autostart(),
                };
                let status = autostart_result(result)?;
                let value = match status.get("state").and_then(Value::as_str) {
                    Some("on" | "needs_user_approval") => json!(true),
                    Some("off") => json!(false),
                    _ => Value::Null,
                };
                Ok((value, true))
            }
            "close_behavior" => {
                if let Some(value) = change {
                    let behavior = serde_json::from_value(value).map_err(|_| internal())?;
                    self.set_close_behavior(principal, behavior)?;
                    return Ok((json!(behavior), true));
                }
                Ok((json!(self.close_behavior()), true))
            }
            "projects_root" => {
                let root = match change {
                    Some(value) => {
                        self.set_projects_root(value.as_str().expect("validated path"))
                            .map_err(|mut error| {
                                if error.code == ErrorCode::InvalidArgument {
                                    error
                                        .details
                                        .insert("expected".into(), json!(setting.expected()));
                                }
                                error
                            })?
                            .projects_root
                    }
                    None => self.projects_root().to_string(),
                };
                Ok((json!(root), true))
            }
            "skip_folder_trust" => {
                let skip = match change {
                    Some(value) => self.set_folder_trust(as_bool(&value))?.skip_folder_trust,
                    None => self.skip_folder_trust(),
                };
                Ok((json!(skip), true))
            }
            NEW_ROLES_PERMISSION => {
                if let Some(value) = change {
                    let permission = serde_json::from_value(value).map_err(|_| internal())?;
                    self.set_new_roles_permission(principal, permission)?;
                    return Ok((json!(permission), true));
                }
                Ok((json!(self.new_roles_permission()), true))
            }
            "desktop_notifications" | "telegram_notifications" => {
                let desktop = setting.id == "desktop_notifications";
                let status = match change {
                    Some(value) => self.notifications.update_channels(self, |mut channels| {
                        if desktop {
                            channels.desktop = as_bool(&value);
                        } else {
                            channels.telegram = as_bool(&value);
                        }
                        channels
                    })?,
                    None => self.notifications.status(),
                };
                let enabled = if desktop {
                    status.channels.desktop
                } else {
                    status.channels.telegram
                };
                Ok((json!(enabled), true))
            }
            "lan_enabled" => Ok((json!(self.lan.status().enabled), true)),
            "lan_port" => Ok((json!(self.lan.status().port), true)),
            "agent_mode" => {
                let project_id = project.ok_or_else(internal)?;
                let store = self.store_handle().ok_or_else(internal)?;
                if let Some(value) = change {
                    let mode = serde_json::from_value(value).map_err(|_| internal())?;
                    let args = SetAgentModeArgs {
                        project_id: project_id.into(),
                        mode,
                    };
                    self.with_git_context(&store, |context| {
                        crate::projects::set_agent_mode(self, context, principal, &args)
                    })
                    .map_err(module_error)?;
                    Ok((json!(mode), true))
                } else {
                    let mode = store
                        .lock()
                        .map_err(|_| internal())?
                        .agent_mode(project_id)
                        .map_err(|_| internal())?;
                    Ok((json!(mode), true))
                }
            }
            "terminal_history_lines" => {
                // core-ipc 24.1: a new value applies to terminals started after it.
                let project_id = project.ok_or_else(internal)?;
                let store = self.store_handle().ok_or_else(internal)?;
                if let Some(value) = change {
                    let lines = value
                        .as_u64()
                        .and_then(|lines| u32::try_from(lines).ok())
                        .expect("validated terminal history");
                    self.with_git_context(&store, |context| {
                        crate::projects::set_terminal_history(
                            self, context, principal, project_id, lines,
                        )
                    })
                    .map_err(module_error)?;
                    return Ok((json!(lines), true));
                }
                let lines = store
                    .lock()
                    .map_err(|_| internal())?
                    .terminal_history(project_id)
                    .map_err(|_| internal())?
                    .ok_or_else(|| not_found("project", project_id))?;
                Ok((json!(lines), true))
            }
            "compaction_rule_paths"
            | "compaction_decisions_path"
            | "compaction_records_directory" => {
                let project_id = project.ok_or_else(internal)?;
                let handle = self.store_handle().ok_or_else(internal)?;
                let changing = change.is_some();
                let read = |store: &crate::store::Store| {
                    let project = store
                        .project(project_id)
                        .map_err(|_| internal())?
                        .filter(|project| project.removed_at.is_none())
                        .ok_or_else(|| not_found("project", project_id))?;
                    let settings = store
                        .compaction_settings(project_id)
                        .map_err(|_| internal())?;
                    let controls = if changing {
                        store
                            .roles(Some(project_id), false)
                            .map_err(|_| internal())?
                            .into_iter()
                            .filter_map(|role| {
                                let control =
                                    role.control.filter(|control| control.idle_compaction)?;
                                Some((role.id, control))
                            })
                            .collect::<Vec<_>>()
                    } else {
                        Vec::new()
                    };
                    Ok::<_, Error<ErrorCode>>((project, settings, controls))
                };
                let (project, mut settings, controls) = {
                    let store = handle.lock().map_err(|_| internal())?;
                    read(&store)?
                };
                if let Some(value) = change {
                    use crate::claude::compaction;
                    let invalid_path = |reason| {
                        error(
                            ErrorCode::InvalidArgument,
                            "Invalid compaction source policy",
                            false,
                            json!({"pointer": "/args/value", "reason": reason}),
                        )
                    };
                    let before = settings.clone();
                    let paths = self.platform.paths.as_ref();
                    match setting.id.as_str() {
                        "compaction_rule_paths" => {
                            settings.rule_paths =
                                serde_json::from_value(value).map_err(|_| internal())?;
                        }
                        "compaction_decisions_path" => {
                            settings.decisions_path = value.as_str().map(str::to_owned);
                        }
                        _ => {
                            settings.records_directory = value
                                .as_str()
                                .map(|path| compaction::approved_directory(paths, path))
                                .transpose()
                                .map_err(|_| invalid_path("compaction_path_not_allowed"))?;
                        }
                    }
                    let checkout = &project.canonical_path;
                    compaction::validate_update(
                        paths,
                        checkout,
                        &before,
                        &settings,
                        controls.iter().map(|(_, control)| (control, control)),
                    )
                    .map_err(invalid_path)?;
                    let store = handle.lock().map_err(|_| internal())?;
                    let (fresh, current, active) = read(&store)?;
                    let policy = |roles: &[(String, crate::wire::control::ControlRole)]| {
                        roles
                            .iter()
                            .map(|(id, control)| {
                                (
                                    id.clone(),
                                    control.restart_path.clone(),
                                    control.corrections_path.clone(),
                                )
                            })
                            .collect::<Vec<_>>()
                    };
                    if fresh.canonical_path != project.canonical_path
                        || fresh.file_id != project.file_id
                        || current != before
                        || policy(&active) != policy(&controls)
                    {
                        return Err(invalid_path("memory_selection_changed"));
                    }
                    store
                        .set_compaction_settings(project_id, &settings)
                        .map_err(|_| internal())?;
                    self.trace("compaction.project_policy.saved");
                }
                let value = match setting.id.as_str() {
                    "compaction_rule_paths" => json!(settings.rule_paths),
                    "compaction_decisions_path" => json!(settings.decisions_path),
                    _ => json!(settings.records_directory),
                };
                let configured = value != setting.default;
                Ok((value, configured))
            }
            _ if setting.kind == "action" => Ok((Value::Null, false)),
            _ => Err(internal()),
        }
    }
}

pub(super) enum SettingChange<'a> {
    Set(&'a Value),
    Reset,
}

fn as_bool(value: &Value) -> bool {
    value.as_bool().expect("validated boolean")
}

fn invalid_value(setting: &Definition) -> Error<ErrorCode> {
    let expected = setting.expected();
    error(
        ErrorCode::InvalidArgument,
        &format!("Expected {expected} for {}", setting.id),
        false,
        json!({"pointer": "/args/value", "id": setting.id, "expected": expected}),
    )
}

/// The preferences file exists and cannot be read (local-engines.md 11.4): the section says so,
/// and launches take the defaults.
fn preferences_unreadable() -> Error<ErrorCode> {
    error(
        ErrorCode::Unavailable,
        "The saved settings cannot be read",
        true,
        json!({"dependency": "preferences"}),
    )
}
