//! Owner-selected conversations. All paths come from the store and the client layout.
mod scan;

use super::*;
use crate::{
    accounts::{gate::Gates, moves::TargetRequest},
    claude::carry,
    store::AccountRecord,
    supervisor::timestamp,
    wire::{
        agents::{
            AccountClient, AdapterAgentMode, AdapterSession, AdapterVerification, PastSessionRef,
            RoleName, RolePermission, StartArgs,
        },
        common::{Principal, PrincipalKind},
        projects::ProjectOrigin,
        terminals::{OwnershipCopySession, PastQuery, PastSession, PastSessions},
    },
};
use roles::not_resumable;
use scan::Home;

pub(super) fn owner(principal: &Principal) -> Result<()> {
    if !matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone) {
        return Err(error(
            ErrorCode::PermissionDenied,
            "Only the owner can browse or resume past sessions",
            false,
            json!({"reason":"owner_only"}),
        ));
    }
    Ok(())
}

struct Candidate {
    row: PastSession,
    root: PathBuf,
    path: PathBuf,
    cwd: PathBuf,
    shared: bool,
}

fn roots(
    service: &Service,
    client: AccountClient,
    accounts: &[AccountRecord],
    paths: &[PathBuf],
) -> Result<Vec<Home>> {
    let owner = service.platform.paths.home();
    let default = owner.join(client.plain_home());
    let env = terminal_environment(service)?;
    let mut homes = Vec::<Home>::new();
    let mut add = |root: PathBuf, account: Option<&AccountRecord>, shared: bool| {
        let root = root.canonicalize().unwrap_or(root);
        let id = account.map(|a| a.account.id.clone());
        if let Some(existing) = homes.iter_mut().find(|home| home.root == root) {
            existing.shared |= shared;
            if let Some(id) = id
                && !existing.accounts.contains(&id)
            {
                existing.accounts.push(id);
            }
            return;
        }
        homes.push(Home {
            root,
            accounts: id.into_iter().collect(),
            shared,
        });
    };
    for account in accounts
        .iter()
        .filter(|a| a.account.client == client && a.removed_at.is_none())
        .map(Some)
        .chain([None])
    {
        if let Some(row) = account {
            if service.require_account_home(row).is_err() {
                continue;
            }
        } else if !service.plain_history_allowed(accounts, client, &default) {
            continue;
        }
        if let Some(row) = account
            && let Some(root) = service.shared_history(row)
        {
            add(root, account, true);
            continue;
        }
        let home = account.map_or(default.as_path(), |a| a.canonical.as_path());
        if client == AccountClient::QwenCode {
            for cwd in paths {
                let root = client
                    .definition()
                    .resume_home(&env, cwd, owner, Some(home));
                if service.plain_history_allowed(accounts, client, &root) {
                    add(root, account, false);
                }
            }
        } else {
            add(home.to_owned(), account, false);
        }
    }
    Ok(homes)
}

fn discover(
    service: &Service,
    db: &SharedStore,
    project: &str,
    client: AccountClient,
    plan: Option<&str>,
) -> Result<Vec<Candidate>> {
    let (accounts, paths, worktrees) = {
        let store = db.lock().expect("store poisoned");
        let row = roles::role_project_record(&store, project)?;
        if row.origin == ProjectOrigin::Sandbox {
            return Err(invalid("/args/project_id"));
        }
        let mut paths = vec![row.canonical_path.as_path().to_owned()];
        let mut worktrees = std::collections::HashMap::new();
        for tree in store.worktrees(project).map_err(store_failure)? {
            if tree.state == worktrees::State::Ready
                && tree.location != worktrees::Location::Main
                && let Some(path) = tree.canonical_path
            {
                paths.push(path.as_path().to_owned());
                worktrees.insert(path.as_path().to_owned(), tree.id);
            }
        }
        (
            store.history_accounts().map_err(store_failure)?,
            paths,
            worktrees,
        )
    };
    let homes = roots(service, client, &accounts, &paths)?;
    let entries = scan::recent(client, &homes, &paths);
    let store = db.lock().expect("store poisoned");
    let accounts = store.history_accounts().map_err(store_failure)?;
    let current_homes = roots(service, client, &accounts, &paths)?;
    let terminals = store.terminals(None, false).map_err(store_failure)?;
    let roles = store.roles(Some(project), false).map_err(store_failure)?;
    let mut result = Vec::new();
    for entry in entries {
        let home = &homes[entry.home];
        if !current_homes.iter().any(|current| {
            current.root == home.root
                && current.accounts == home.accounts
                && current.shared == home.shared
        }) || !service.history_session_allowed(&store, client, &entry.id)?
        {
            continue;
        }
        let mut account_id = home.accounts.first().cloned();
        if home.accounts.len() > 1
            && let Some(terminal) = roles
                .iter()
                .find(|r| {
                    r.session.as_ref().is_some_and(|session| {
                        session.client == client && session.id.as_deref() == Some(entry.id.as_str())
                    })
                })
                .and_then(|r| r.terminal_id.as_deref())
            && let Some(row) = store.terminal(terminal).map_err(store_failure)?
            && let Some(binding) = store
                .claude_account(
                    terminal,
                    store
                        .conversation_generation(terminal, row.generation, client, Some(&entry.id))
                        .map_err(store_failure)?,
                )
                .map_err(store_failure)?
            && home.accounts.contains(&binding.account_id)
        {
            account_id = Some(binding.account_id);
        }
        let live = store
            .claude_lease(&entry.id, "", client)
            .map_err(store_failure)?
            .is_some_and(|l| l.active)
            || plain_live(service, &store, &terminals, (client, &entry.id), "")?.is_some();
        let can_move_to_plan = plan.is_some_and(|target| {
            Some(target) != account_id.as_deref()
                && (client == AccountClient::ClaudeCode
                    || (home.shared && home.accounts.iter().any(|id| id == target)))
        });
        result.push(Candidate {
            row: PastSession {
                client,
                session_id: entry.id,
                account_id,
                worktree_id: worktrees.get(&entry.cwd).cloned(),
                title: entry.title,
                last_activity: timestamp(
                    chrono::DateTime::<chrono::Utc>::from(entry.modified).timestamp_millis(),
                ),
                live,
                can_move_to_plan,
            },
            root: home.root.clone(),
            path: entry.path,
            cwd: entry.cwd,
            shared: home.shared,
        });
    }
    Ok(result)
}

#[cfg(test)]
impl Service {
    pub(crate) fn report_past_history_stages(
        &self,
        project: &crate::store::ProjectRecord,
        client: AccountClient,
        root: &Path,
        transcript: &Path,
        session_id: &str,
        listed: &PastSessions,
    ) {
        let db = self.store_handle().expect("fixture store is available");
        let store = db.lock().expect("fixture store is unlocked");
        let row = roles::role_project_record(&store, &project.id)
            .unwrap_or_else(|_| panic!("fixture project is stored"));
        let checkouts = [row.canonical_path.as_path().to_owned()];
        let accounts = store
            .history_accounts()
            .unwrap_or_else(|_| panic!("fixture accounts load"));
        let ownership_allowed = self.history_session_allowed(&store, client, session_id);
        drop(store);
        let homes = roots(self, client, &accounts, &checkouts)
            .unwrap_or_else(|_| panic!("fixture history roots load"));
        let raw_cwd = Path::new(&project.path);
        let raw_resolves_to_project = self
            .platform
            .paths
            .canonicalize(raw_cwd)
            .is_ok_and(|path| path == row.canonical_path);
        let listed_session = listed
            .sessions
            .iter()
            .any(|row| row.session_id == session_id);
        eprintln!(
            "history filter: raw_resolves_to_project={raw_resolves_to_project} ownership_checked={} ownership_allowed={} listed_count={} listed_session={listed_session}",
            ownership_allowed.is_ok(),
            ownership_allowed.is_ok_and(|allowed| allowed),
            listed.sessions.len(),
        );
        scan::report_history_stages(client, &homes, &checkouts, root, transcript, raw_cwd);
    }

    pub(crate) fn assert_past_checkout_controls(
        client: AccountClient,
        project: &crate::store::ProjectRecord,
    ) {
        scan::assert_checkout_controls(client, project.canonical_path.as_path());
    }
}

/// The plain terminal that has this session open: it was started on it, or its client was seen
/// writing the session's file. The second is for the list and a new start only. It knows a session
/// that the client began there itself, and it can take the fresh file of an agent beside it in the
/// same folder for its own, so it never holds an agent back from its own session.
fn plain_live(
    service: &Service,
    store: &Store,
    terminals: &[TerminalRecord],
    (client, id): (AccountClient, &str),
    own: &str,
) -> Result<Option<TerminalRecord>> {
    let started = store
        .session_terminal(client, id, own)
        .map_err(store_failure)?;
    if started.is_some() {
        return Ok(started);
    }
    Ok(terminals
        .iter()
        .filter(|row| matches!(row.state, State::Starting | State::Running))
        .find(|row| {
            service
                .pty
                .get(&row.id)
                .and_then(|session| session.running())
                .is_some_and(|process| {
                    process.hand_session.as_ref().is_some_and(|monitor| {
                        monitor
                            .current
                            .lock()
                            .expect("hand session snapshot poisoned")
                            .as_ref()
                            .is_some_and(|o| {
                                o.client == client && o.file.as_ref().is_some_and(|f| f.id == id)
                            })
                    })
                })
        })
        .cloned())
}

/// A session goes on in one process only, and this terminal has it: its place names the tab.
pub(super) fn session_open(client: AccountClient, row: &TerminalRecord) -> Failure {
    error(
        ErrorCode::NotResumable,
        "The conversation is open in another terminal; end it there first",
        false,
        json!({"reason": "lease_held", "terminal": {
            "id": row.id, "client": client, "position": row.position,
        }}),
    )
}

/// Whether a refusal is `session_open`'s, which ends with that terminal.
pub(super) fn is_session_open(failure: &Failure) -> bool {
    failure.code == ErrorCode::NotResumable && failure.details.contains_key("terminal")
}

/// Whether a plain terminal, `own` when it starts again, can go on with this saved session.
pub(super) fn check_free(
    service: &Service,
    store: &Store,
    (client, id): (AccountClient, &str),
    own: &str,
) -> Result<()> {
    if store.outside_recovery(client, id).map_err(store_failure)? {
        return Err(not_resumable("outside_authority"));
    }
    if store
        .claude_lease(id, "", client)
        .map_err(store_failure)?
        .is_some()
    {
        return Err(not_resumable("lease_held"));
    }
    let terminals = store.terminals(None, false).map_err(store_failure)?;
    match plain_live(service, store, &terminals, (client, id), own)? {
        Some(row) => Err(session_open(client, &row)),
        None => Ok(()),
    }
}

pub(crate) fn list(
    service: &Service,
    db: &SharedStore,
    principal: &Principal,
    project: Option<&str>,
    query: &PastQuery,
) -> Result<PastSessions> {
    owner(principal)?;
    let project = project.ok_or_else(|| invalid("/args/project_id"))?;
    // The picker is advisory. A missing policy or no eligible account must
    // not hide conversations the owner can still continue in place.
    let plan_account_id = managed_plan::start_hint(
        service,
        db,
        project,
        query.role_key.as_deref().unwrap_or("agent"),
        query.client,
    )
    .ok()
    .flatten();
    let candidates = discover(
        service,
        db,
        project,
        query.client,
        plan_account_id.as_deref(),
    )?;
    let ownership_copy = query
        .role_key
        .as_deref()
        .filter(|_| query.client == AccountClient::ClaudeCode)
        .and_then(|key| find_ownership_copy(service, db, project, key, &candidates));
    Ok(PastSessions {
        sessions: candidates
            .into_iter()
            .map(|candidate| candidate.row)
            .collect(),
        plan_account_id,
        ownership_copy,
    })
}

/// Only offer a copy of the stopped role's current conversation, under the
/// account whose current sign-in owns the copy.
fn find_ownership_copy(
    service: &Service,
    db: &SharedStore,
    project: &str,
    key: &str,
    candidates: &[Candidate],
) -> Option<OwnershipCopySession> {
    let (previous, cwd, account) = {
        let store = db.lock().expect("store poisoned");
        let role = store
            .roles(Some(project), false)
            .ok()?
            .into_iter()
            .find(|role| role.key == key && role.client == AccountClient::ClaudeCode)?;
        let terminal = store.terminal(role.terminal_id.as_deref()?).ok()??;
        if matches!(terminal.state, State::Starting | State::Running) {
            return None;
        }
        let session = role.session?;
        let generation = store
            .conversation_generation(
                &terminal.id,
                terminal.generation,
                session.client,
                session.id.as_deref(),
            )
            .ok()?;
        let account = store.claude_account(&terminal.id, generation).ok()??;
        let account = store.account(&account.account_id).ok()??;
        (session.id?, terminal.cwd_canonical, account)
    };
    let mut copies = candidates.iter().filter_map(|candidate| {
        if candidate.row.live
            || candidate.row.session_id == previous
            || candidate.row.account_id.as_ref() != Some(&account.account.id)
            || candidate.cwd != cwd.as_path()
            || candidate.root != account.canonical.as_path()
        {
            return None;
        }
        let organization =
            crate::claude::Generation::copy_organization(&candidate.path, &previous)?;
        Some((candidate, organization))
    });
    let (copy, organization) = copies.next()?;
    if copies.next().is_some()
        || service
            .claude_resume_owner(&account, cwd.as_path())?
            .organization
            != organization
    {
        return None;
    }
    Some(OwnershipCopySession {
        session: PastSessionRef {
            client: AccountClient::ClaudeCode,
            account_id: Some(account.account.id),
            session_id: copy.row.session_id.clone(),
        },
        last_message_at: crate::claude::Generation::copy_last_message_time(&copy.path)?,
    })
}

pub(super) struct Selection {
    pub binding: AdapterSession,
    pub account_id: Option<String>,
    pub cwd: Cwd,
    origin: Candidate,
}

impl Selection {
    pub(super) fn read(
        service: &Service,
        db: &SharedStore,
        project: &str,
        source: &PastSessionRef,
        target: Option<&str>,
    ) -> Result<Self> {
        let origin = discover(service, db, project, source.client, None)?
            .into_iter()
            .find(|c| {
                c.row.session_id == source.session_id && c.row.account_id == source.account_id
            })
            .ok_or_else(|| not_resumable("missing"))?;
        let selection = Self {
            // As with plain-tab adoption, this is the checked input to the
            // adapter. Its new generation starts pending until a trusted hook.
            binding: AdapterSession {
                client: source.client,
                id: Some(source.session_id.clone()),
                bound_by: None,
                verification: AdapterVerification::Verified,
                resumable: true,
                bound_at: None,
            },
            account_id: target
                .map(str::to_owned)
                .or_else(|| source.account_id.clone()),
            cwd: origin.row.worktree_id.as_ref().map_or_else(
                || roles::project_cwd(project),
                |id| Cwd::Worktree {
                    worktree_id: id.clone(),
                },
            ),
            origin,
        };
        selection.check(service, &db.lock().expect("store poisoned"))?;
        Ok(selection)
    }

    pub(super) fn check(&self, service: &Service, store: &Store) -> Result<()> {
        let row = &self.origin.row;
        self.check_home(service, store)?;
        check_free(service, store, (row.client, &row.session_id), "")
    }

    fn check_home(&self, service: &Service, store: &Store) -> Result<()> {
        let source = &self.origin.row;
        let accounts = store.history_accounts().map_err(store_failure)?;
        if !roots(
            service,
            source.client,
            &accounts,
            std::slice::from_ref(&self.origin.cwd),
        )?
        .iter()
        .any(|home| {
            home.root == self.origin.root
                && home.shared == self.origin.shared
                && source
                    .account_id
                    .as_ref()
                    .map_or_else(|| home.accounts.is_empty(), |id| home.accounts.contains(id))
        }) || !service.history_session_allowed(store, source.client, &source.session_id)?
        {
            return Err(not_resumable("missing"));
        }
        Ok(())
    }

    pub(super) fn moving(&self) -> bool {
        self.account_id != self.origin.row.account_id
    }

    pub(super) fn carries_file(&self) -> bool {
        self.moving() && self.binding.client == AccountClient::ClaudeCode
    }

    /// The copy that a start on another account needs, whole and beside its place. It takes as long
    /// as the disk needs, so the caller has no lock of the store.
    pub(super) fn stage_history(&self, target: &Path) -> Result<carry::Staged> {
        let origin = &self.origin;
        let route = carry::route(&origin.root, target, &origin.row.session_id)
            .map_err(moves::carry_failure)?;
        if route.source != origin.path {
            return Err(not_resumable("missing"));
        }
        let staged = carry::stage(&route).map_err(moves::carry_failure)?;
        if !staged.verified().map_err(|_| internal())? {
            return Err(moves::unsupported("history_conflict"));
        }
        Ok(staged)
    }

    /// The copy is made, and the start has not taken the store yet.
    #[cfg(test)]
    pub(super) fn pass_copied(&self, service: &Service) {
        let id = &self.origin.row.session_id;
        service.pty.pass_gate(&format!("{id}/copied"));
    }

    /// The same for a plain terminal. An account that is gone is refused by the checks of the start.
    pub(super) fn stage_for_shell(
        &self,
        service: &Service,
        store: &SharedStore,
    ) -> Option<Result<carry::Staged>> {
        let id = self.account_id.as_ref().filter(|_| self.carries_file())?;
        let account = store.lock().expect("store poisoned").account(id);
        let home = service.account_home(&account.ok()??)?;
        let staged = self.stage_history(&home);
        #[cfg(test)]
        self.pass_copied(service);
        Some(staged)
    }

    pub(super) fn prepare(
        &self,
        service: &Service,
        project: &str,
        role: &str,
        permission: RolePermission,
        cwd: &Path,
    ) -> Result<()> {
        if cwd != self.origin.cwd {
            return Err(not_resumable("missing"));
        }
        {
            let store = service.store_handle().ok_or_else(internal)?;
            self.check_home(service, &store.lock().expect("store poisoned"))?;
        }
        let source = &self.origin.row;
        if !self.moving() {
            if source.client != AccountClient::Codex {
                let found = crate::claude::Transcript::find_for(
                    source.client,
                    &self.origin.root,
                    &source.session_id,
                )
                .ok()
                .flatten();
                if !found.is_some_and(|file| file.path == self.origin.path) {
                    return Err(not_resumable("missing"));
                }
            }
            return Ok(());
        }
        if source.client != AccountClient::ClaudeCode && !self.origin.shared {
            return Err(moves::unsupported("plain_home"));
        }
        let target = service.admit_move_target(&TargetRequest {
            role_key: role,
            source: source.account_id.as_deref().unwrap_or_default(),
            target: self.account_id.as_deref().ok_or_else(internal)?,
            client: source.client,
            cwd,
            project: Some(project),
            confirm_spend: false,
            billing: None,
            permission,
            // Only the person opens a past session.
            by_hand: true,
            by_agent: false,
        })?;
        // The actual Claude copy waits for the launch-time gate checks.
        if !self.carries_file()
            && service
                .shared_history(&target)
                .and_then(|root| root.canonicalize().ok())
                .as_ref()
                != Some(&self.origin.root)
        {
            return Err(moves::unsupported("plain_home"));
        }
        Ok(())
    }
}

/// Puts the copy in its place once the start has passed its checks under the lock of the store, or
/// refuses it where somebody has gone on with the conversation since.
pub(super) fn place(staged: carry::Staged) -> Result<()> {
    staged.check().map_err(moves::carry_failure)?;
    staged.place().map_err(moves::carry_failure)?;
    Ok(())
}

pub(super) fn project_mode(store: &Store, project: &str) -> Result<AdapterAgentMode> {
    store
        .agent_mode(project)
        .map_err(store_failure)?
        .ok_or_else(|| {
            error(
                ErrorCode::Conflict,
                "The project has no agent mode",
                false,
                json!({"reason":"agent_mode_unset"}),
            )
        })
}

impl Manager {
    pub(super) fn create_past(
        &self,
        service: &Arc<Service>,
        db: &SharedStore,
        receipt: &Receipt,
        args: &CreateArgs,
        source: &PastSessionRef,
    ) -> Result<JsonObject> {
        owner(&receipt.request.principal)?;
        if args.shell.is_some()
            || args.env.is_some()
            || args.accounts.is_some()
            || matches!(args.cwd, Cwd::Path { .. })
        {
            return Err(invalid("/args/resume_past"));
        }
        let (project, single) = {
            let store = db.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let project = resolve_location(service, &store, &args.cwd)?
                .project
                .ok_or_else(|| invalid("/args/cwd"))?;
            let single = project_mode(&store, &project)? == AdapterAgentMode::Single;
            (project, single)
        };
        if single {
            return self.start_role(
                service,
                db,
                receipt,
                &StartArgs {
                    refusal_id: None,
                    local: None,
                    sandbox: None,
                    profile: None,
                    project_id: project,
                    role: RoleName {
                        key: "agent".into(),
                        title: Some(
                            args.title
                                .clone()
                                .unwrap_or_else(|| source.client.program().into()),
                        ),
                    },
                    client: Some(source.client),
                    client_chosen: false,
                    resume_past: Some(source.clone()),
                    account_id: args.target_account_id.clone(),
                    by_plan: false,
                    expect_account_id: None,
                    confirm_full_limit: None,
                    confirm_unknown_limit: None,
                    size: args.size,
                    managed: None,
                    resume_from_session: None,
                    cwd: None,
                    model: None,
                    effort: None,
                    prompt: None,
                    control: None,
                    task: None,
                },
                args.target_account_id.is_some(),
            );
        }
        let operations = self.project_role_operations(&project);
        let _order = operations.lock().expect("role operations poisoned");
        let selection = Selection::read(
            service,
            db,
            &project,
            source,
            args.target_account_id.as_deref(),
        )?;
        // The answer is a command for the person to run, which asks the client for nothing.
        let permission = RolePermission::Default;
        if let Some(id) = selection
            .account_id
            .as_deref()
            .filter(|_| !selection.moving())
        {
            service.check_start_gates(id, Some(&project), Gates::PressedWithoutUnknown)?;
        }
        selection.prepare(service, &project, "", permission, &selection.origin.cwd)?;
        let option = if source.client == AccountClient::Codex {
            "resume"
        } else {
            "--resume"
        };
        self.start(
            service,
            db,
            receipt,
            Start {
                cwd: selection.cwd.clone(),
                shell: Some(ShellArgs {
                    program: Some(source.client.program().into()),
                    args: Some(vec![option.into(), source.session_id.clone()]),
                }),
                accounts: Accounts::Past(Box::new(selection)),
                env: Vec::new(),
                project_run: None,
                target: Target::New {
                    title: args.title.clone(),
                    size: args.size.unwrap_or(DEFAULT_SIZE),
                },
            },
        )
    }
}

impl Selection {
    pub(super) fn bindings(&self) -> Vec<AccountBinding> {
        self.account_id
            .iter()
            .map(|id| AccountBinding {
                account_id: id.clone(),
                client: self.binding.client,
                resolved_by: ResolvedBy::Explicit,
            })
            .collect()
    }

    pub(super) fn check_shell(
        &self,
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
        env: &mut Environment,
        staged: Option<Result<carry::Staged>>,
    ) -> Result<()> {
        self.check(service, store)?;
        if project_mode(store, row.project_id.as_deref().ok_or_else(internal)?)?
            != AdapterAgentMode::Team
        {
            return Err(error(
                ErrorCode::Conflict,
                "The agent mode changed during launch",
                true,
                json!({"reason":"agent_mode_changed"}),
            ));
        }
        if row.cwd_canonical.as_path() != self.origin.cwd {
            return Err(not_resumable("missing"));
        }
        if let Some(id) = &self.account_id {
            let account = store
                .account(id)
                .map_err(store_failure)?
                .ok_or_else(|| not_found("account", id))?;
            service.require_start_key(&account)?;
            service.require_account_home(&account)?;
            if self.moving()
                && let Some(refusal) = crate::accounts::moves::metered_refusal(&account)
            {
                return Err(refusal);
            }
            let gates = if self.moving() {
                Gates::StrictHandover
            } else {
                Gates::PressedWithoutUnknown
            };
            if let Some(refusal) = crate::accounts::gate::asked_refusal(
                service,
                store,
                &account,
                row.project_id.as_deref(),
                now(),
                gates,
            )
            .map_err(store_failure)?
            {
                return Err(refusal);
            }
            if self.carries_file() {
                place(staged.ok_or_else(internal)??)?;
            }
        } else if let Some(name) = self.binding.client.home_variable() {
            env.remove(OsStr::new(name));
        }
        Ok(())
    }
}
