use serde_json::{Value, json};

use super::{autostart_result, error, internal, module_error, not_found, object};
use crate::{
    settings::{Definition, Scope, definition},
    supervisor::Service,
    wire::{
        JsonObject,
        common::{Error, ErrorCode, Principal, PrincipalKind},
        control::SetAgentModeArgs,
        settings::SettingResult,
    },
};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

impl Service {
    pub(super) fn setting(
        &self,
        principal: &Principal,
        id: &str,
        project: Option<&str>,
        change: Option<SettingChange<'_>>,
    ) -> Result<JsonObject> {
        let setting = definition(id).ok_or_else(|| not_found("setting", id))?;
        let op = match change {
            Some(SettingChange::Set(_)) => "settings.set",
            Some(SettingChange::Reset) => "settings.reset",
            None => "settings.get",
        };
        let project = self.setting_scope(principal, setting, project, op)?;
        let value = match change {
            None => None,
            Some(change) => {
                if setting.guard == "ui_confirmation" {
                    return Err(error(
                        ErrorCode::PermissionDenied,
                        &setting.managed_in.as_ref().map_or_else(
                            || "Change this setting in Settings and confirm it there".into(),
                            |place| format!("Confirm this change in {place}"),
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
            "language" | "terminal_screen_reader" | "developer_mode" | "show_deploy" => {
                let preference = self.ui_preference(&setting.id, project, change)?;
                let configured = preference.is_some();
                Ok((
                    preference.unwrap_or_else(|| setting.default.clone()),
                    configured,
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
