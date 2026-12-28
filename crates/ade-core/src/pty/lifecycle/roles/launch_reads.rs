//! Reacquire the role's launch order after a vendor read, before using its answer.

use super::*;

use std::{fs, io::ErrorKind};

use ade_platform::host_os;
use serde_json::Value;

pub(super) struct LaunchReads<'a, 's> {
    pub(super) operations: &'a Mutex<()>,
    pub(super) order: Option<MutexGuard<'a, ()>>,
    pub(super) turn: Option<crate::git::RepositoryTurn<'s>>,
    pub(super) service: &'s Service,
    pub(super) store: &'a SharedStore,
    pub(super) principal: &'a Principal,
    pub(super) plan_pick: bool,
    pub(super) generated_title: bool,
}

#[derive(PartialEq, Eq)]
struct LaunchState {
    role: Option<AdapterRole>,
    occupied: bool,
    terminal: Option<(u64, State, Option<String>, CanonicalPath)>,
    stopped_by_person: bool,
    recovery: Option<(String, EpisodeState)>,
    project: ProjectRecord,
    mode: Option<AdapterAgentMode>,
    account_plan: crate::store::account_plan::AccountPlanRevision,
    location: Location,
    caller_set: Option<ControlSet>,
}

#[derive(PartialEq, Eq)]
pub(super) struct AccountState {
    home: CanonicalPath,
    folder: ade_platform::FileId,
    sign_in: crate::wire::accounts::AccountSignIn,
    overage: crate::wire::accounts::AccountOverage,
}

type FileRevision = (ade_platform::FileId, fs::Metadata);

pub(super) struct CodexFiles(Vec<(PathBuf, Option<FileRevision>)>);

impl CodexFiles {
    pub(super) fn read(
        platform: &Platform,
        program: &Path,
        home: &Path,
        cwd: &Path,
    ) -> Result<Self> {
        let mut paths = vec![
            program.to_owned(),
            home.join("config.toml"),
            home.join("requirements.toml"),
        ];
        paths.extend(
            billing_route::project_ancestors(cwd).map(|dir| dir.join(".codex/config.toml")),
        );
        if host_os() == HostOs::Linux {
            paths.extend(
                ["config.toml", "requirements.toml"].map(|file| Path::new("/etc/codex").join(file)),
            );
        }
        let files = paths
            .into_iter()
            .map(|path| file_revision(platform, &path).map(|revision| (path, revision)))
            .collect::<Result<_>>()?;
        Ok(Self(files))
    }

    pub(super) fn current(&self, platform: &Platform) -> Result<bool> {
        for (path, before) in &self.0 {
            let after = file_revision(platform, path)?;
            let same = match (before, after) {
                (None, None) => true,
                (Some((file, metadata)), Some((current, revision))) => {
                    file == &current && ade_platform::same_file_revision(metadata, &revision)
                }
                _ => false,
            };
            if !same {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn file_revision(platform: &Platform, path: &Path) -> Result<Option<FileRevision>> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some((
            platform.paths.file_id(path).map_err(|_| changed())?,
            metadata,
        ))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(changed()),
    }
}

impl LaunchReads<'_, '_> {
    pub(super) fn read<T>(
        &mut self,
        role: &AdapterRole,
        location: &Location,
        row: &TerminalRecord,
        question: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let before = self.state(role, location, row)?;
        let repository = self.turn.take();
        let had_turn = repository.is_some();
        drop(repository);
        drop(self.order.take());
        let answer = question();
        self.order = Some(self.operations.lock().expect("role operations poisoned"));
        if had_turn {
            self.turn = Some(repository_turn(self.service, self.store, &role.project_id)?);
        }
        if before != self.state(role, location, row)? {
            return Err(changed());
        }
        answer
    }

    pub(super) fn account(
        &self,
        resolve: &ResolveArgs,
        account: &LaunchAccount,
        gates: Gates,
    ) -> Result<AccountState> {
        let store = self.store.lock().expect("store poisoned");
        let (id, selected_by) = crate::accounts::select(&store, resolve)?;
        if id != account.account_id || selected_by != account.resolved_by {
            return Err(changed());
        }
        let row = store
            .account(&id)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("account", &id))?;
        self.service.require_account_home(&row)?;
        if row.account.client != resolve.client
            || row.account.kind != account.kind
            || crate::claude::launch_home(&row.account)? != account.home
        {
            return Err(changed());
        }
        if gates != Gates::Skipped {
            if self.plan_pick {
                if let Some(hold) =
                    crate::pick::Hold::on(&store, &id, now()).map_err(store_failure)?
                {
                    return Err(managed_plan::held_after_choice(&hold));
                }
            } else {
                gate::refuse_held(&store, &id)?;
            }
            let project = resolve.project_id.as_deref();
            let at = now();
            let refusal = if gates.asked() {
                gate::asked_refusal(self.service, &store, &row, project, at, gates)
            } else {
                gate::start_refusal(
                    &store,
                    &row,
                    project,
                    at,
                    self.service.accounts.limits.fresh_ms,
                )
            }
            .map_err(store_failure)?;
            if let Some(refusal) = refusal {
                return Err(refusal);
            }
        }
        let mut sign_in = row.account.sign_in;
        sign_in.checked_at = None;
        Ok(AccountState {
            home: row.canonical,
            folder: row.file_id,
            sign_in,
            overage: row.account.overage,
        })
    }

    pub(super) fn finish_new_tab(&self, role: &mut AdapterRole) -> Result<u64> {
        let store = self.store.lock().expect("store poisoned");
        if self.generated_title {
            let roles = store
                .roles(Some(&role.project_id), true)
                .map_err(store_failure)?;
            let set = role.control.as_ref().ok_or_else(internal)?.set;
            role.title = generated_title(set, self.principal.kind == PrincipalKind::Role, &roles);
        }
        next_tab_position(&store, &role.project_id)
    }

    fn state(
        &self,
        role: &AdapterRole,
        location: &Location,
        row: &TerminalRecord,
    ) -> Result<LaunchState> {
        self.service.pty.check_stopping()?;
        let store = self.store.lock().expect("store poisoned");
        let project = role_project_record(&store, &role.project_id)?;
        check_pause(self.service, &store, self.principal, &project.id)?;
        super::super::handovers::refuse(&store, &role.id)?;
        let mode = store.agent_mode(&project.id).map_err(store_failure)?;
        let mut current = store.role(&role.id).map_err(store_failure)?;
        if let Some(current) = &mut current {
            // Output and unread mail do not change the launch's authority or session.
            current.usage = None;
            current.unread_mail = false;
            current.unread_mail_count = None;
        }
        let occupied = current.is_none()
            && store
                .roles(Some(&project.id), false)
                .map_err(store_failure)?
                .into_iter()
                .any(|other| {
                    mode == Some(AdapterAgentMode::Single)
                        || other.key == role.key
                        || (!self.generated_title
                            && other.legacy_title.is_some()
                            && same_title(other.shown_title(), role.shown_title()))
                });
        let terminal = store.terminal(&row.id).map_err(store_failure)?;
        if let Some(terminal) = &terminal {
            super::super::moves::refuse_moving(self.service.pty.session(terminal)?.as_ref())?;
        }
        let stopped_by_person = store
            .claude_generation(&row.id, row.generation)
            .map_err(store_failure)?
            .is_some_and(|generation| generation.stopped_by_person);
        let recovery = store
            .open_episode(&role.id)
            .map_err(store_failure)?
            .map(|episode| (episode.id, episode.state));
        let cwd = location.worktree.as_ref().map_or_else(
            || project_cwd(&project.id),
            |id| Cwd::Worktree {
                worktree_id: id.clone(),
            },
        );
        let location = role_location(self.service, &store, &project.id, &cwd)?;
        Ok(LaunchState {
            role: current,
            occupied,
            terminal: terminal.map(|row| {
                (
                    row.generation,
                    row.state,
                    row.worktree_id,
                    row.cwd_canonical,
                )
            }),
            stopped_by_person,
            recovery,
            account_plan: store
                .effective_account_plan(&project.id)
                .map_err(store_failure)?
                .revision(),
            project,
            mode,
            location,
            caller_set: crate::ipc::control::grants::current_set(&store, self.principal)?.set,
        })
    }
}

const LAUNCH_CHANGED: &str = "launch_changed";

/// Nothing of this launch was used. An automatic caller should look again.
pub(in crate::pty) fn is_launch_changed(failure: &Failure) -> bool {
    failure.code == ErrorCode::Conflict
        && failure.details.get("reason").and_then(Value::as_str) == Some(LAUNCH_CHANGED)
}

pub(super) fn changed() -> Failure {
    error(
        ErrorCode::Conflict,
        "The start changed while the agent's program was answering. Try the start again.",
        true,
        json!({"reason": LAUNCH_CHANGED}),
    )
}
