use std::{
    fs::{self, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use ade_platform::{CanonicalPath, PlatformError};
use serde_json::json;
use uuid::Uuid;

use super::{Config, Service};
use crate::{
    ipc::{error, internal},
    lan::records::write_private,
    settings::{
        CLEANUP_DAYS, CLEANUP_MODE, CLEANUP_PROJECT_MODE, DOCUMENT_LANGUAGE,
        DOCUMENT_LANGUAGE_INHERIT, PROJECT_DOCUMENT_LANGUAGE, Scope, definition,
    },
    wire::{
        agents::{AccountClient, AnswerLanguage, RolePermission, RoleProfile, RoleProfileInput},
        common::{Error, ErrorCode, Principal},
        events::SubscriptionData,
        session::{SetFolderTrustResult, SetProjectsRootResult},
        worktrees::{CleanupMode, CleanupProjectMode},
    },
};

type RootError = Error<ErrorCode>;
type Preferences = serde_json::Map<String, serde_json::Value>;
const ROOT_OP: &str = "core.set_projects_root";
const TRUST_OP: &str = "core.set_folder_trust";
pub(crate) const NEW_ROLES_PERMISSION: &str = "new_roles_permission";

#[derive(Debug, serde::Deserialize, serde::Serialize)]
pub(crate) struct DocumentLanguage {
    pub(crate) language: AnswerLanguage,
    pub(crate) project_choice: bool,
}

impl Default for DocumentLanguage {
    fn default() -> Self {
        Self {
            language: AnswerLanguage::En,
            project_choice: false,
        }
    }
}

impl DocumentLanguage {
    pub(crate) fn default_preference(scope: Scope) -> serde_json::Value {
        match scope {
            Scope::App => json!(Self::default().language),
            Scope::Project => json!(DOCUMENT_LANGUAGE_INHERIT),
        }
    }
}

/// The cleanup settings as they hold for one project (core-ipc 4.4.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CleanupSettings {
    /// The project's own mode, or the computer's where the project has none.
    pub(crate) mode: CleanupMode,
    pub(crate) project_mode: CleanupProjectMode,
    pub(crate) days: u32,
}

impl CleanupSettings {
    /// What cannot be read counts as `off`: no folder goes by a guess.
    fn read(preferences: &Preferences, project: &str) -> Self {
        let project_mode = saved(
            preferences,
            CLEANUP_PROJECT_MODE,
            &project_key(project, CLEANUP_PROJECT_MODE),
        )
        .unwrap_or(CleanupProjectMode::Off);
        let days = saved(preferences, CLEANUP_DAYS, CLEANUP_DAYS);
        let mode = match project_mode {
            _ if days.is_none() => CleanupMode::Off,
            CleanupProjectMode::Inherit => {
                saved(preferences, CLEANUP_MODE, CLEANUP_MODE).unwrap_or(CleanupMode::Off)
            }
            CleanupProjectMode::Off => CleanupMode::Off,
            CleanupProjectMode::Suggest => CleanupMode::Suggest,
            CleanupProjectMode::Automatic => CleanupMode::Automatic,
        };
        Self {
            mode,
            project_mode,
            days: days.unwrap_or(DEFAULT_CLEANUP_DAYS),
        }
    }
}

impl Default for CleanupSettings {
    fn default() -> Self {
        Self {
            mode: CleanupMode::Suggest,
            project_mode: CleanupProjectMode::Inherit,
            days: DEFAULT_CLEANUP_DAYS,
        }
    }
}

const DEFAULT_CLEANUP_DAYS: u32 = 3;

fn project_key(project: &str, id: &str) -> String {
    format!("{project}/{id}")
}

/// The saved value or the registry's default; none for one that the setting does not have.
fn saved<T: serde::de::DeserializeOwned>(
    preferences: &Preferences,
    id: &str,
    key: &str,
) -> Option<T> {
    let setting = definition(id)?;
    let value = preferences.get(key).unwrap_or(&setting.default);
    if !setting.accepts(value) {
        return None;
    }
    serde_json::from_value(value.clone()).ok()
}

impl Service {
    pub(crate) fn set_projects_root(&self, path: &str) -> Result<SetProjectsRootResult, RootError> {
        let _change = self.settings_change.lock().map_err(|_| internal())?;
        let path = normalize_projects_root(path, self.platform.paths.home());
        let root = self.validate_projects_root(&path)?;
        if root != self.projects_root() {
            self.save_setting(
                "projects_root",
                root.to_string().into(),
                ROOT_OP,
                "Could not save the projects folder",
            )?;
            let mut state = self.state.lock().map_err(|_| internal())?;
            state.projects_root = Some(root.clone());
            self.hub
                .publish(SubscriptionData::CoreUpdated(state.clone()), None);
        }
        Ok(SetProjectsRootResult {
            projects_root: root.to_string(),
        })
    }

    pub(crate) fn set_folder_trust(&self, skip: bool) -> Result<SetFolderTrustResult, RootError> {
        let _change = self.settings_change.lock().map_err(|_| internal())?;
        if skip != self.skip_folder_trust() {
            self.save_setting(
                "skip_folder_trust",
                skip.into(),
                TRUST_OP,
                "Could not save the folder trust setting",
            )?;
            let mut state = self.state.lock().map_err(|_| internal())?;
            state.skip_folder_trust = Some(skip);
            self.hub
                .publish(SubscriptionData::CoreUpdated(state.clone()), None);
        }
        Ok(SetFolderTrustResult {
            skip_folder_trust: skip,
        })
    }

    fn validate_projects_root(&self, path: &Path) -> Result<CanonicalPath, RootError> {
        let paths = self.platform.paths.as_ref();
        if !path.is_absolute() {
            return Err(error(
                ErrorCode::InvalidArgument,
                "The projects folder needs an absolute path",
                false,
                json!({"pointer": "/path", "reason": "not_absolute"}),
            ));
        }
        let root = paths
            .canonicalize(path)
            .map_err(|cause| path_error(cause, path))?;
        let directory = root.as_path();
        match fs::metadata(directory) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(missing(path)),
            Err(cause) => return Err(folder_error(cause.kind(), path)),
        }
        let store = self.store_handle().ok_or_else(internal)?;
        let projects = store
            .lock()
            .map_err(|_| internal())?
            .projects(false)
            .map_err(|_| internal())?;
        if let Some(project) = projects
            .iter()
            .find(|project| paths.is_within(&project.canonical_path, &root))
        {
            return Err(inside_project(project.canonical_path.as_path()));
        }
        for ancestor in directory.ancestors() {
            match fs::symlink_metadata(ancestor.join(".git")) {
                Ok(_) => return Err(inside_project(ancestor)),
                Err(cause) if cause.kind() == ErrorKind::NotFound => {}
                Err(cause) => return Err(folder_error(cause.kind(), path)),
            }
        }
        // Try the same create and unlink permissions a scan and later worktree setup need.
        fs::read_dir(directory).map_err(|cause| folder_error(cause.kind(), path))?;
        let probe = directory.join(format!(".ade-write-{}", Uuid::now_v7()));
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&probe)
            .map_err(|cause| folder_error(cause.kind(), path))?;
        drop(file);
        fs::remove_file(probe).map_err(|cause| folder_error(cause.kind(), path))?;
        Ok(root)
    }

    fn save_setting(
        &self,
        key: &str,
        value: toml::Value,
        op: &str,
        message: &str,
    ) -> Result<(), RootError> {
        let paths = self.platform.paths.as_ref();
        let path = paths.dirs().config.join("config.toml");
        let save_error = || {
            error(
                ErrorCode::OsError,
                message,
                false,
                json!({"op": op, "platform_code": "config_write"}),
            )
        };
        let mut file = Config::read_file(&path).map_err(|_| save_error())?;
        file.insert(key.into(), value);
        Config::read_table(&self.platform, &file, |_| super::StartError::internal())
            .map_err(|_| save_error())?;
        let body = toml::to_string(&file).map_err(|_| save_error())?;
        // The directory flush can fail after the rename. Follow the visible
        // config in that case, so a restart and this process agree.
        if write_private(paths, &path, body.as_bytes()).is_err()
            && !fs::read_to_string(&path).is_ok_and(|written| written == body)
        {
            return Err(save_error());
        }
        Ok(())
    }
}

fn normalize_projects_root(path: &str, home: &Path) -> PathBuf {
    let path = Path::new(path.trim());
    match path.strip_prefix("~") {
        Ok(relative) => home.join(relative),
        Err(_) => path.to_path_buf(),
    }
}

fn missing(path: &Path) -> RootError {
    error(
        ErrorCode::PathNotFound,
        "The projects folder does not exist",
        false,
        json!({"path": path}),
    )
}

fn folder_error(kind: ErrorKind, path: &Path) -> RootError {
    if matches!(kind, ErrorKind::NotFound | ErrorKind::NotADirectory) {
        return missing(path);
    }
    error(
        ErrorCode::ProjectsRootNotWritable,
        "The projects folder could not be read and written",
        false,
        json!({"path": path}),
    )
}

fn inside_project(path: &Path) -> RootError {
    error(
        ErrorCode::ProjectsRootInsideProject,
        "The projects folder is inside a project",
        false,
        json!({"project_path": path}),
    )
}

fn path_error(cause: PlatformError, path: &Path) -> RootError {
    match cause {
        PlatformError::Io { source, .. } => folder_error(source.kind(), path),
        PlatformError::NotFound { .. } => missing(path),
        PlatformError::PathTooLong { len, max } => error(
            ErrorCode::PathTooLong,
            "The projects folder path is too long",
            false,
            json!({"len": len, "max": max}),
        ),
        PlatformError::UnsupportedPath { reason } if reason.wire_reason().is_some() => error(
            ErrorCode::PathUnsupported,
            "This path is unsupported",
            false,
            json!({"reason": reason.wire_reason()}),
        ),
        cause => error(
            ErrorCode::OsError,
            "Could not inspect the projects folder",
            false,
            json!({"op": ROOT_OP, "platform_code": cause.code()}),
        ),
    }
}

impl Service {
    pub(crate) fn preferred_codex_launcher(&self) -> Option<std::path::PathBuf> {
        let stored = self.ui_preference("codex_launcher", None, None).ok()??;
        let path = std::path::PathBuf::from(stored.as_str()?);
        crate::homes::codex_process::supported_launcher(&path).then_some(path)
    }

    pub(crate) fn ui_preference(
        &self,
        id: &str,
        project: Option<&str>,
        change: Option<serde_json::Value>,
    ) -> Result<Option<serde_json::Value>, RootError> {
        let _change = self.settings_change.lock().map_err(|_| internal())?;
        self.stored_preference(id, project, change.map(Some))
    }

    pub(crate) fn document_language_preference(
        &self,
        principal: &Principal,
        id: &str,
        project: Option<&str>,
        change: Option<Option<serde_json::Value>>,
    ) -> Result<Option<AnswerLanguage>, RootError> {
        let _change = self.settings_change.lock().map_err(|_| internal())?;
        let _device = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        Ok(self
            .stored_preference(id, project, change)?
            .and_then(|value| serde_json::from_value(value).ok()))
    }

    /// As with `chosen_language`, do one atomic file read without taking the settings lock.
    /// Launch planning can run with the store locked.
    pub(crate) fn document_language(&self, project: &str) -> DocumentLanguage {
        let Ok((_, preferences)) = self.ui_preferences() else {
            return DocumentLanguage::default();
        };
        let explicit: Option<AnswerLanguage> = saved(
            &preferences,
            PROJECT_DOCUMENT_LANGUAGE,
            &project_key(project, PROJECT_DOCUMENT_LANGUAGE),
        );
        DocumentLanguage {
            language: explicit
                .or_else(|| saved(&preferences, DOCUMENT_LANGUAGE, DOCUMENT_LANGUAGE))
                .unwrap_or_else(|| DocumentLanguage::default().language),
            project_choice: explicit.is_some(),
        }
    }

    /// The caller holds `settings_change`.
    fn stored_preference(
        &self,
        id: &str,
        project: Option<&str>,
        change: Option<Option<serde_json::Value>>,
    ) -> Result<Option<serde_json::Value>, RootError> {
        let paths = self.platform.paths.as_ref();
        let (path, mut preferences) = self.ui_preferences()?;
        let key = project.map_or_else(|| id.to_owned(), |project| project_key(project, id));
        if let Some(value) = change {
            if let Some(value) = value {
                preferences.insert(key.clone(), value);
            } else if preferences.remove(&key).is_none() {
                return Ok(None);
            }
            let body = serde_json::to_vec(&preferences).map_err(|_| internal())?;
            write_private(paths, &path, &body).map_err(|_| internal())?;
        }
        Ok(preferences.remove(&key))
    }

    /// Read once when the core starts. A file that cannot be read gives the client's own mode.
    pub(super) fn load_new_roles_permission(&self) {
        let stored = self
            .ui_preference(NEW_ROLES_PERMISSION, None, None)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_value(value).ok());
        if let Some(permission) = stored {
            self.state
                .lock()
                .expect("core state poisoned")
                .new_roles_permission = Some(permission);
        }
    }

    /// The setting for new roles (control.md 4.1). It changes no role that exists.
    pub(crate) fn set_new_roles_permission(
        &self,
        principal: &Principal,
        permission: RolePermission,
    ) -> Result<(), RootError> {
        let _change = self.settings_change.lock().map_err(|_| internal())?;
        let _pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        if permission != self.new_roles_permission() {
            self.stored_preference(NEW_ROLES_PERMISSION, None, Some(Some(json!(permission))))?;
            let mut state = self.state.lock().map_err(|_| internal())?;
            state.new_roles_permission = Some(permission);
            self.hub
                .publish(SubscriptionData::CoreUpdated(state.clone()), None);
        }
        Ok(())
    }

    /// What a role gets as the core creates it (control.md 4.1). A client that does not take the
    /// value gets the default. A request that names a permission saves its own once the client has
    /// launched.
    pub(crate) fn new_role_profile(
        &self,
        client: AccountClient,
        request: Option<RoleProfileInput>,
    ) -> Option<RoleProfile> {
        if !client.definition().capabilities.role_profile
            || request.is_some_and(|profile| profile.permission.is_some())
        {
            return None;
        }
        RoleProfile {
            answer_language: None,
            permission: self.new_roles_permission(),
        }
        .kept()
    }

    /// The interface language chosen in Settings; `None` while it follows the system.
    /// A notice asks while the store is locked, so this takes no settings lock:
    /// `set_projects_root` holds that one when it locks the store.
    pub(crate) fn chosen_language(&self) -> Option<String> {
        let (_, preferences) = self.ui_preferences().ok()?;
        let chosen = preferences.get("language")?.as_str()?;
        (chosen != "system").then(|| chosen.to_owned())
    }

    /// All three from one read of the file, so an answer never mixes two states. Like
    /// `chosen_language` it takes no settings lock.
    pub(crate) fn cleanup_settings(&self, project: &str) -> CleanupSettings {
        match self.ui_preferences() {
            Ok((_, preferences)) => CleanupSettings::read(&preferences, project),
            Err(_) => CleanupSettings {
                mode: CleanupMode::Off,
                project_mode: CleanupProjectMode::Off,
                days: DEFAULT_CLEANUP_DAYS,
            },
        }
    }

    fn ui_preferences(&self) -> Result<(PathBuf, Preferences), RootError> {
        let path = self.platform.paths.dirs().state.join("ui-settings.json");
        let preferences = crate::lan::records::read(&path)
            .map_err(|_| internal())?
            .unwrap_or_default();
        Ok((path, preferences))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ade_platform::{Autostart, fake};
    use std::collections::HashMap;

    #[test]
    fn registry_defaults_match_core_defaults() {
        use crate::{
            lan::records::LanFile, settings::REGISTRY, store::Store,
            wire::session::NotificationChannels,
        };

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(fake::FakeConfig::new(root.path())).unwrap();
        fs::create_dir_all(platform.paths.projects_root_default()).unwrap();
        let config = Config::read(&platform).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        // Leave agent_mode out of the insert so SQLite supplies the project default.
        store
            .connection()
            .execute(
                "INSERT INTO projects (id, key, name, path, canonical_path, file_id,
                  common_dir, common_dir_file_id, default_branch, state, added_at, updated_at)
                 VALUES ('project', 'project', 'Project', '/project', '/project', 'file',
                  '/project/.git', 'common', 'main', 'ok', 0, 0)",
                [],
            )
            .unwrap();
        let lan = LanFile::default();
        let channels = NotificationChannels::default();
        let compaction = store.compaction_settings("project").unwrap();
        let defaults = HashMap::from([
            // These four preferences had device-local defaults before the shared registry.
            ("language", json!("system")),
            ("terminal_screen_reader", json!(false)),
            ("developer_mode", json!(false)),
            ("show_deploy", json!(true)),
            // ADE-204: the theme follows each device's scheme by default.
            ("theme", json!("system")),
            // The web bundle's own default (ui/src/terminal/preferences.ts).
            ("terminal_option_as_meta", json!(false)),
            ("skip_folder_trust", json!(config.skip_folder_trust)),
            ("new_roles_permission", json!(RolePermission::default())),
            (
                DOCUMENT_LANGUAGE,
                DocumentLanguage::default_preference(Scope::App),
            ),
            (
                PROJECT_DOCUMENT_LANGUAGE,
                DocumentLanguage::default_preference(Scope::Project),
            ),
            (
                "start_at_login",
                json!(matches!(
                    platform.lifetime.autostart().unwrap(),
                    Autostart::On | Autostart::NeedsUserApproval
                )),
            ),
            ("close_behavior", json!(store.close_behavior().unwrap())),
            ("desktop_notifications", json!(channels.desktop)),
            ("telegram_notifications", json!(channels.telegram)),
            ("lan_enabled", json!(lan.enabled)),
            ("lan_port", json!(lan.port)),
            ("agent_mode", json!(store.agent_mode("project").unwrap())),
            ("compaction_rule_paths", json!(compaction.rule_paths)),
            (
                "compaction_decisions_path",
                json!(compaction.decisions_path),
            ),
            (
                "compaction_records_directory",
                json!(compaction.records_directory),
            ),
            (
                "terminal_history_lines",
                json!(store.terminal_history("project").unwrap()),
            ),
            // What the plan says of a project whose person never chose (core-ipc 4.4.9).
            ("worktree_cleanup", json!(CleanupMode::Suggest)),
            ("worktree_cleanup_days", json!(DEFAULT_CLEANUP_DAYS)),
            ("gpu_kept_free_with_screen_gib", json!(4)),
            ("gpu_kept_free_without_screen_gib", json!(1)),
            (
                "worktree_cleanup_project",
                json!(CleanupProjectMode::Inherit),
            ),
        ]);
        for setting in REGISTRY.iter() {
            if setting.id == "projects_root" {
                let path = setting
                    .default
                    .as_str()
                    .expect("the registry must name the projects folder default");
                assert_eq!(
                    normalize_projects_root(path, platform.paths.home()),
                    platform.paths.projects_root_default(),
                    "projects_root default"
                );
                continue;
            }
            match defaults.get(setting.id.as_str()) {
                Some(actual) => assert_eq!(&setting.default, actual, "{} default", setting.id),
                None if setting.default.is_null() => {}
                None => panic!("{} has no default comparison", setting.id),
            }
        }
    }

    #[test]
    fn projects_root_input_trims_and_expands_home() {
        let home = std::env::temp_dir();
        let home = home.as_path();
        let folder = home.join("example projects");
        assert_eq!(
            normalize_projects_root(&format!("\t {} \n", folder.display()), home),
            folder
        );
        assert_eq!(
            normalize_projects_root(" \t~/example projects \n", home),
            folder
        );
        assert_eq!(normalize_projects_root("~", home), home);
        assert_eq!(
            normalize_projects_root("~someone/project", home),
            Path::new("~someone/project")
        );
    }
}
