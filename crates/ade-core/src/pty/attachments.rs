//! Use the current Codex terminal's ordinary input queue for one attachment reference.

use std::sync::{Arc, Weak};

use ade_platform::{CanonicalPath, FileId};
use serde_json::json;

use super::{InputCompletion, Manager, Result, State, WaitReason, enter, input, terminal};
use crate::{
    events::ConnectionId,
    ipc::{error, internal},
    supervisor::Service,
    wire::{
        accounts::ResolveArgs,
        agents::{AccountClient, AdapterNote, AdapterState},
        common::{ErrorCode, Principal},
        worktrees,
    },
};

#[derive(Clone)]
pub(crate) struct Target {
    pub project: String,
    pub terminal: String,
    pub generation: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Checkout {
    pub root: CanonicalPath,
    pub identity: FileId,
}

#[derive(Clone)]
pub(crate) struct Draft {
    pub checkout: Checkout,
    pub role: Option<String>,
    pub session: Option<String>,
    submissions: u64,
    process: Weak<super::Running>,
}

pub(crate) struct Paste {
    pub stream: u32,
    pub data: Vec<u8>,
    pub needs_image: bool,
    pub automatic: bool,
}

fn restart() -> super::Failure {
    error(
        ErrorCode::GenerationMismatch,
        "The agent was restarted. Attach the file again",
        false,
        json!({"reason": "attachment_generation"}),
    )
}

fn draft_refusal(reason: &str) -> super::Failure {
    error(
        ErrorCode::Conflict,
        "The current terminal cannot accept an attachment in its draft",
        false,
        json!({"reason": reason}),
    )
}

fn codex(tab: &super::Terminal) -> bool {
    tab.agent
        .as_ref()
        .is_some_and(|agent| agent.client == AccountClient::Codex)
        || (tab.agent.is_none()
            && tab
                .hand_session
                .as_ref()
                .is_some_and(|hand| hand.client == Some(AccountClient::Codex)))
}

pub(crate) fn registered_checkout(
    store: &super::Store,
    target: &Target,
) -> Result<(super::TerminalRecord, Checkout)> {
    let row = terminal(store, &target.terminal)?;
    if row.project_id.as_deref() != Some(target.project.as_str()) {
        return Err(draft_refusal("attachment_checkout"));
    }
    let project = store
        .project(&target.project)
        .map_err(super::store_failure)?
        .filter(|project| project.removed_at.is_none())
        .ok_or_else(|| draft_refusal("attachment_checkout"))?;
    if row.generation != target.generation || row.state != State::Running {
        return Err(restart());
    }
    let checkout = if let Some(id) = &row.worktree_id {
        let tree = store
            .worktree(id)
            .map_err(super::store_failure)?
            .filter(|tree| {
                tree.project_id == target.project && tree.state == worktrees::State::Ready
            })
            .ok_or_else(|| draft_refusal("attachment_checkout"))?;
        Checkout {
            root: tree
                .canonical_path
                .ok_or_else(|| draft_refusal("attachment_checkout"))?,
            identity: tree
                .file_id
                .ok_or_else(|| draft_refusal("attachment_checkout"))?,
        }
    } else {
        Checkout {
            root: project.canonical_path,
            identity: project.file_id,
        }
    };
    Ok((row, checkout))
}

impl Draft {
    fn for_tab(tab: &super::Terminal, checkout: Checkout, process: &Arc<super::Running>) -> Self {
        Self {
            checkout,
            role: tab.agent.as_ref().map(|agent| agent.role_id.clone()),
            session: tab
                .agent
                .as_ref()
                .and_then(|agent| agent.binding.session.id.clone())
                .or_else(|| tab.hand_session.as_ref()?.session_id.clone()),
            submissions: process.writer.owner_input().submissions,
            process: Arc::downgrade(process),
        }
    }

    pub(crate) fn check(&self, current: &Self) -> Result<()> {
        if !Weak::ptr_eq(&self.process, &current.process)
            || self.role != current.role
            || (self.session.is_some() && self.session != current.session)
        {
            return Err(restart());
        }
        if self.checkout != current.checkout {
            return Err(draft_refusal("attachment_storage"));
        }
        current.check_writer()
    }

    pub(crate) fn check_writer(&self) -> Result<()> {
        if self
            .process
            .upgrade()
            .is_some_and(|process| !process.writer.is_stopped())
        {
            Ok(())
        } else {
            Err(restart())
        }
    }
}

#[derive(PartialEq, Eq)]
struct ImageRoute {
    selection: ResolveArgs,
    cwd: CanonicalPath,
    model: String,
}

impl ImageRoute {
    fn from_tab(target: &Target, tab: &super::Terminal, cwd: CanonicalPath) -> Option<Self> {
        let (account, role, model) = if let Some(agent) = &tab.agent {
            (
                tab.accounts
                    .iter()
                    .flatten()
                    .find(|account| account.client == AccountClient::Codex)?
                    .account_id
                    .clone(),
                Some(agent.role_id.clone()),
                agent
                    .observed_model
                    .clone()
                    .or_else(|| agent.model.clone())?,
            )
        } else {
            let hand = tab.hand_session.as_ref()?;
            (hand.account_id.clone()?, None, hand.model.clone()?)
        };
        Some(Self {
            selection: ResolveArgs {
                client: AccountClient::Codex,
                account_id: Some(account),
                role_id: role,
                project_id: Some(target.project.clone()),
            },
            cwd,
            model,
        })
    }
}

impl Manager {
    /// Returns the live binding without lending the lifecycle or store lock to the caller.
    pub(crate) fn attachment_draft(&self, service: &Service, target: &Target) -> Result<Draft> {
        let session = self.get(&target.terminal).ok_or_else(restart)?;
        let _lifecycle = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let (_, checkout, tab, process) = self.attachment_tab(service, target, &session)?;
        Ok(Draft::for_tab(&tab, checkout, &process))
    }

    fn attachment_tab(
        &self,
        service: &Service,
        target: &Target,
        session: &super::Session,
    ) -> Result<(
        CanonicalPath,
        Checkout,
        super::Terminal,
        Arc<super::Running>,
    )> {
        let store = service.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        let (row, checkout) = registered_checkout(&store, target)?;
        let process = session
            .running()
            .filter(|process| process.generation == target.generation)
            .ok_or_else(restart)?;
        if session
            .replaced
            .lock()
            .expect("PTY successor poisoned")
            .is_some()
        {
            return Err(restart());
        }
        session.refuse_moving()?;
        let cwd = row.cwd_canonical.clone();
        if !service.platform.paths.is_within(&checkout.root, &cwd) {
            return Err(draft_refusal("attachment_checkout"));
        }
        let tab = self.load_view(service, &store, row)?;
        if !codex(&tab) || process.in_dialogue() || process.sign_in_account.is_some() {
            return Err(draft_refusal("attachment_client"));
        }
        Ok((cwd, checkout, tab, process))
    }

    pub(crate) fn insert_attachment(
        &self,
        service: &Service,
        connection: ConnectionId,
        principal: &Principal,
        target: &Target,
        binding: &Draft,
        paste: Paste,
    ) -> Result<InputCompletion> {
        let key = (connection, paste.stream);
        let (session, _) = self.control(key, target.generation)?;
        if session.id != target.terminal {
            return Err(draft_refusal("attachment_stream"));
        }

        let image_route = if paste.needs_image {
            let (cwd, checkout, tab, process) = self.attachment_tab(service, target, &session)?;
            binding.check(&Draft::for_tab(&tab, checkout, &process))?;
            let route = ImageRoute::from_tab(target, &tab, cwd)
                .ok_or_else(|| draft_refusal("attachment_image_unknown"))?;
            match service.codex_image_input(&route.selection, route.cwd.as_path(), &route.model) {
                Some(true) => Some(route),
                Some(false) => return Err(draft_refusal("attachment_image_unsupported")),
                None => return Err(draft_refusal("attachment_image_unknown")),
            }
        } else {
            None
        };

        // Model catalogue reads may touch disk. Recheck the live tab and its control stream
        // before queueing a paste on this generation's writer.
        let lifecycle = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let (control, _) = self.control(key, target.generation)?;
        if !Arc::ptr_eq(&session, &control) {
            return Err(restart());
        }
        let (cwd, checkout, tab, process) = self.attachment_tab(service, target, &session)?;
        binding.check(&Draft::for_tab(&tab, checkout, &process))?;
        if process.ownership_waits()
            || tab.waits.as_ref().is_some_and(|wait| {
                matches!(
                    wait.reason,
                    WaitReason::Question
                        | WaitReason::Permission
                        | WaitReason::HooksQuestion
                        | WaitReason::Limit
                        | WaitReason::MoveBlocked
                        | WaitReason::StartUnconfirmed
                )
            })
            || tab.agent.as_ref().is_some_and(|agent| {
                matches!(
                    agent.state,
                    AdapterState::Ended | AdapterState::WaitingApproval | AdapterState::AtLimit
                ) || agent.notes.contains(&AdapterNote::OwnershipQuestion)
            })
        {
            return Err(draft_refusal("attachment_draft"));
        }
        if paste.needs_image && ImageRoute::from_tab(target, &tab, cwd) != image_route {
            return Err(draft_refusal("attachment_image_unknown"));
        }
        // The device fence can wait for a file write on another connection. The writer
        // serializes the paste with stop, so the tab lifecycle can proceed during that wait.
        drop(lifecycle);
        let _pass = enter(&service.lan.fence, principal)?;
        if !service.hub.is_open(connection) {
            return Err(draft_refusal("attachment_connection"));
        }
        let (control, current) = self.control(key, target.generation)?;
        if !Arc::ptr_eq(&session, &control) || !Arc::ptr_eq(&process, &current) {
            return Err(restart());
        }
        session.refuse_moving()?;
        let reserved = process.writer.reserve_input(paste.data.len())?;
        let stood = process.writer.line_stands();
        let (completion, activity) =
            reserved.submit_in_draft(paste.data, paste.automatic.then_some(binding.submissions))?;
        if process.writer.line_stands() != stood {
            process
                .adapter_dirty
                .store(true, std::sync::atomic::Ordering::Release);
        }
        if activity && let Some(agent) = &process.agent {
            agent.input();
        }
        Ok(completion)
    }
}
