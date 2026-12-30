use std::sync::{Arc, Mutex};

use crate::{
    claude::{compaction, memory},
    store::{ProjectRecord, Store, control::ProjectCompactionSettings},
    supervisor::Service,
    wire::{
        agents::AdapterRole,
        common::{AuthScheme, Error, ErrorCode, Principal, PrincipalKind},
        projects::{
            MemoryConfirmArgs, MemoryFile, MemoryKind, MemoryPreview, MemoryScope, MemoryState,
            ProjectOrigin,
        },
    },
};
use serde_json::json;

use super::{error, internal, not_found};

type SharedStore = Arc<Mutex<Store>>;

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

fn require_owner(principal: &Principal, op: &str) -> Result<()> {
    if principal.kind == PrincipalKind::Owner && principal.via == AuthScheme::Peer {
        Ok(())
    } else {
        Err(crate::ipc::control::grants::denied(
            principal.set,
            op,
            "owner_only",
        ))
    }
}

fn invalid(reason: &'static str) -> Error<ErrorCode> {
    error(
        ErrorCode::InvalidArgument,
        "Project memory selection is unavailable",
        false,
        json!({"pointer": "/args", "reason": reason}),
    )
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub(crate) project: ProjectRecord,
    pub(crate) settings: ProjectCompactionSettings,
    protected: Vec<String>,
    roster: Vec<AdapterRole>,
}

impl Snapshot {
    pub(crate) fn load(store: &Store, scope: &MemoryScope) -> Result<Self> {
        let project = store
            .project(&scope.project_id)
            .map_err(|_| internal())?
            .filter(|row| row.removed_at.is_none() && row.origin != ProjectOrigin::Sandbox)
            .ok_or_else(|| not_found("project", &scope.project_id))?;
        let settings = store
            .compaction_settings(&project.id)
            .map_err(|_| internal())?;
        let protected = store
            .memory_sources(&project.id, scope.role_id.as_deref())
            .map_err(|_| internal())?;
        let roster = store
            .roles(Some(&project.id), false)
            .map_err(|_| internal())?;
        let snapshot = Self {
            project,
            settings,
            protected,
            roster,
        };
        if let Some(id) = &scope.role_id {
            snapshot.role(id)?;
        }
        Ok(snapshot)
    }

    pub(crate) fn revalidate(&self, store: &Store, scope: &MemoryScope) -> Result<()> {
        let fresh = Self::load(store, scope)?;
        if self.project.canonical_path != fresh.project.canonical_path
            || self.project.file_id != fresh.project.file_id
            || self.settings != fresh.settings
            || self.protected != fresh.protected
            || !self
                .roster
                .iter()
                .map(role_policy)
                .eq(fresh.roster.iter().map(role_policy))
        {
            return Err(invalid("memory_selection_changed"));
        }
        Ok(())
    }

    fn role(&self, id: &str) -> Result<&AdapterRole> {
        self.roster
            .iter()
            .find(|role| role.id == id && memory::eligible(role))
            .ok_or_else(|| invalid("memory_role_unavailable"))
    }

    fn preview(&self, service: &Service, scope: &MemoryScope) -> Result<MemoryPreview> {
        let paths = service.platform.paths.as_ref();
        let root = &self.project.canonical_path;
        if paths.file_id(root.as_path()).ok().as_ref() != Some(&self.project.file_id) {
            return Err(invalid("memory_selection_changed"));
        }
        if let Some(id) = &scope.role_id {
            let role = self.role(id)?;
            let control = role.control.as_ref().ok_or_else(internal)?;
            let required = [
                (MemoryKind::Corrections, &control.corrections_path),
                (MemoryKind::Restart, &control.restart_path),
            ]
            .into_iter()
            .filter_map(|(kind, path)| path.is_none().then_some(kind))
            .collect();
            return Ok(MemoryPreview {
                files: memory::role_files(
                    paths,
                    root,
                    &self.settings,
                    &self.protected,
                    role,
                    &self.roster,
                ),
                required,
                configured: control.restart_path.is_some() || control.corrections_path.is_some(),
            });
        }
        Ok(MemoryPreview {
            files: memory::project_files(paths, root, &self.settings, &self.protected),
            required: Vec::new(),
            configured: !self.settings.rule_paths.is_empty()
                || self.settings.decisions_path.is_some(),
        })
    }
}

type ControlPolicy<'a> = (
    crate::wire::control::ControlSet,
    bool,
    Option<&'a str>,
    Option<&'a str>,
);

fn role_policy(
    role: &AdapterRole,
) -> (
    &str,
    &str,
    crate::wire::agents::AccountClient,
    bool,
    Option<ControlPolicy<'_>>,
) {
    (
        &role.id,
        &role.key,
        role.client,
        role.standing.is_some(),
        role.control.as_ref().map(|control| {
            (
                control.set,
                control.idle_compaction,
                control.restart_path.as_deref(),
                control.corrections_path.as_deref(),
            )
        }),
    )
}

fn snapshot(shared: &SharedStore, scope: &MemoryScope) -> Result<Snapshot> {
    let store = shared.lock().map_err(|_| internal())?;
    Snapshot::load(&store, scope)
}

pub(super) fn preview(
    service: &Service,
    shared: &SharedStore,
    principal: &Principal,
    scope: &MemoryScope,
) -> Result<MemoryPreview> {
    require_owner(principal, "project.memory_preview")?;
    snapshot(shared, scope)?.preview(service, scope)
}

pub(super) fn confirm(
    service: &Service,
    shared: &SharedStore,
    principal: &Principal,
    args: &MemoryConfirmArgs,
) -> Result<()> {
    require_owner(principal, "project.memory_confirm")?;
    let snapshot = snapshot(shared, &args.scope)?;
    let preview = snapshot.preview(service, &args.scope)?;
    let choices = selected(&preview.files, &args.paths)?;
    if let Some(id) = &args.scope.role_id {
        let role = snapshot.role(id)?;
        let original = role.control.as_ref().ok_or_else(internal)?;
        let mut control = original.clone();
        for choice in choices {
            match choice.kind {
                MemoryKind::Corrections => control.corrections_path = Some(choice.path.clone()),
                MemoryKind::Restart => control.restart_path = Some(choice.path.clone()),
                _ => return Err(invalid("memory_selection_changed")),
            }
        }
        control.idle_compaction = true;
        compaction::validate_update(
            service.platform.paths.as_ref(),
            &snapshot.project.canonical_path,
            &snapshot.settings,
            &snapshot.settings,
            [(original, &control)],
        )
        .map_err(invalid)?;
        service
            .pty
            .confirm_role_memory(service, shared, principal, args, snapshot, control)?;
        return Ok(());
    }
    let mut settings = snapshot.settings.clone();
    for choice in choices {
        match choice.kind {
            MemoryKind::Rules => settings.rule_paths.push(choice.path.clone()),
            MemoryKind::Decisions => settings.decisions_path = Some(choice.path.clone()),
            _ => return Err(invalid("memory_selection_changed")),
        }
    }
    compaction::validate_update(
        service.platform.paths.as_ref(),
        &snapshot.project.canonical_path,
        &snapshot.settings,
        &settings,
        snapshot
            .roster
            .iter()
            .filter_map(|role| role.control.as_ref())
            .filter(|control| control.idle_compaction)
            .map(|control| (control, control)),
    )
    .map_err(invalid)?;
    let store = shared.lock().map_err(|_| internal())?;
    snapshot.revalidate(&store, &args.scope)?;
    store
        .confirm_project_memory(&snapshot.project.id, &settings, &args.paths)
        .map_err(|_| internal())?;
    service.trace("compaction.discovery.project_confirmed");
    Ok(())
}

fn selected<'a>(choices: &'a [MemoryFile], selected: &[String]) -> Result<Vec<&'a MemoryFile>> {
    let matched: Vec<_> = choices
        .iter()
        .filter(|file| file.state == MemoryState::Suggested && selected.contains(&file.path))
        .collect();
    if matched.is_empty() || matched.len() != selected.len() {
        return Err(invalid("memory_selection_changed"));
    }
    Ok(matched)
}
