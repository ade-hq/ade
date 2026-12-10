//! Stop running role generations at a reached subscription ceiling or project
//! share, at the end of their turn (accounts.md 4.4).

use crate::{accounts::gate, wire::agents::AccountClient};

use super::*;

/// The running role generations one gate check covers.
#[derive(Clone, Debug)]
pub(crate) enum GateScope {
    /// A new reading or a changed ceiling of this account.
    Account(String),
    /// Changed account settings of this project.
    Project(String),
    /// The end of a turn in this tab.
    Terminal(String),
    /// The end of a Codex turn in this tab: the account's limits are read
    /// first, within the reading interval, then its generations are checked.
    Turn(String),
}

struct GateTarget {
    project: String,
    account: String,
    client: AccountClient,
    generation: u64,
}

impl GateTarget {
    fn read(
        store: &Store,
        terminal: &str,
        generation: u64,
    ) -> std::result::Result<Option<Self>, crate::store::StoreError> {
        let Some(row) = store.terminal(terminal)? else {
            return Ok(None);
        };
        let Some(project) = row.project_id.filter(|_| row.state == State::Running) else {
            return Ok(None);
        };
        let Some(Some(client)) = store.role_generation_client(terminal, generation)? else {
            return Ok(None);
        };
        let Some(binding) = store.claude_account(terminal, generation)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            project,
            account: binding.account_id,
            client,
            generation,
        }))
    }

    fn covered(&self, terminal: &str, scope: &GateScope) -> bool {
        match scope {
            GateScope::Account(id) => self.account == *id,
            GateScope::Project(id) => self.project == *id,
            GateScope::Terminal(id) | GateScope::Turn(id) => terminal == id,
        }
    }
}

/// What one check of a running generation decided.
enum Decision {
    Clear,
    Unknown(&'static str),
    Pending(&'static str),
    Stop(gate::Check, String),
}

impl Manager {
    /// Check the gates on a thread of its own: a stop takes the tab's
    /// lifecycle lock, which the caller may hold, and a Codex turn reads the
    /// account's limits first. The thread enters the caller's runtime, where
    /// the stop's notification is sent from.
    pub(crate) fn check_gates(&self, service: &Arc<Service>, scope: GateScope) {
        let worker = service.clone();
        let runtime = tokio::runtime::Handle::try_current().ok();
        let spawned = std::thread::Builder::new()
            .name("ade-limit-gates".into())
            .spawn(move || {
                let _context = runtime.as_ref().map(tokio::runtime::Handle::enter);
                worker.pty.enforce_gates(&worker, scope);
            });
        if spawned.is_err() {
            service.trace("account.gate_check_failed");
        }
    }

    fn enforce_gates(&self, service: &Arc<Service>, scope: GateScope) {
        let Some(store) = service.store_handle() else {
            return;
        };
        let scope = match scope {
            GateScope::Turn(terminal) => match self.read_turn_limits(service, &store, &terminal) {
                Ok(Some(account)) => GateScope::Account(account),
                Ok(None) => GateScope::Terminal(terminal),
                Err(_) => {
                    service.trace("account.gate_check_failed");
                    GateScope::Terminal(terminal)
                }
            },
            scope => scope,
        };
        for session in self.all() {
            if self
                .enforce_gate(service, &store, &session, &scope)
                .is_err()
            {
                service.trace("account.gate_check_failed");
            }
        }
    }

    /// After a Codex turn, read the limits of the tab's account when a gate
    /// applies to it (accounts.md 4.3, 4.4). The read keeps its minimum
    /// interval and stores what it finds; its own errors leave the gate to the
    /// stored reading. Returns the account whose generations to check.
    fn read_turn_limits(
        &self,
        service: &Service,
        store: &SharedStore,
        terminal: &str,
    ) -> Result<Option<String>> {
        let Some(process) = self.get(terminal).and_then(|session| session.running()) else {
            return Ok(None);
        };
        let account = {
            let store = store.lock().expect("store poisoned");
            let Some(target) =
                GateTarget::read(&store, terminal, process.generation).map_err(store_failure)?
            else {
                return Ok(None);
            };
            let Some(row) = store.account(&target.account).map_err(store_failure)? else {
                return Ok(None);
            };
            if target.client != AccountClient::Codex
                || gate::checks(&store, &row, Some(&target.project), now())
                    .map_err(store_failure)?
                    .is_empty()
            {
                return Ok(None);
            }
            target.account
        };
        let _ = service.read_account_limits(&account);
        Ok(Some(account))
    }

    fn enforce_gate(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        session: &Arc<Session>,
        scope: &GateScope,
    ) -> Result<()> {
        let Some(process) = session.running() else {
            return Ok(());
        };
        let target = {
            let store = store.lock().expect("store poisoned");
            GateTarget::read(&store, &session.id, process.generation).map_err(store_failure)?
        };
        let Some(target) = target.filter(|target| target.covered(&session.id, scope)) else {
            return Ok(());
        };
        // The same order as a role stop: the project's role operations, then
        // the tab's lifecycle, then the store.
        let operations = self.project_role_operations(&target.project);
        let _order = operations.lock().expect("role operations poisoned");
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let Some(process) = session
            .running()
            .filter(|process| process.generation == target.generation)
        else {
            return Ok(());
        };
        let last_write = process.writer.last_write();
        let decision = {
            // The store stays locked from the gates through the input fence,
            // so an edit of a limit or a project's settings lands either
            // before this check or after the stop (accounts.md 4.4).
            let mut store = store.lock().expect("store poisoned");
            let Some(row) = store.account(&target.account).map_err(store_failure)? else {
                return Ok(());
            };
            let checks =
                gate::checks(&store, &row, Some(&target.project), now()).map_err(store_failure)?;
            if checks.is_empty() {
                return Ok(());
            }
            // An unknown gate never stops a running generation (accounts.md 4.4).
            let unknown = checks.iter().find_map(gate::Check::reason);
            match gate::stopping(checks) {
                None => unknown.map_or(Decision::Clear, Decision::Unknown),
                Some(check) => {
                    let reason = check.reason().unwrap_or_default();
                    let adapter = store
                        .claude_generation(&session.id, target.generation)
                        .map_err(store_failure)?;
                    let turn_ended = match target.client {
                        AccountClient::ClaudeCode => adapter
                            .as_ref()
                            .is_some_and(|adapter| adapter.confirmed_idle(last_write)),
                        AccountClient::Codex => process.turn_ended(last_write),
                        _ => false,
                    };
                    // Input that reached the tab since the check starts a new turn.
                    if !turn_ended || !process.writer.stop_if_unchanged(last_write) {
                        Decision::Pending(reason)
                    } else {
                        // The role header shows the reason the core recorded.
                        if let Some(mut adapter) = adapter {
                            adapter.binding.gate_stop = Some(check.stop_record());
                            store
                                .save_claude(&session.id, &adapter)
                                .map_err(store_failure)?;
                            process
                                .adapter_dirty
                                .store(true, std::sync::atomic::Ordering::Release);
                        }
                        Decision::Stop(check, row.account.label)
                    }
                }
            }
        };
        let trace = |reason: &str, stage: &'static str| {
            let tag = json!({
                "account_id": target.account,
                "terminal_id": session.id,
                "reason": reason,
            });
            service
                .platform
                .trace
                .emit(&tag.to_string(), None, Stage::Core(stage));
        };
        match decision {
            Decision::Clear => trace("clear", "account.gate_clear"),
            Decision::Unknown(reason) => trace(reason, "account.gate_unknown"),
            // The stop waits for the end of the turn; the next one checks again.
            Decision::Pending(reason) => trace(reason, "account.gate_pending"),
            Decision::Stop(check, label) => {
                trace(check.reason().unwrap_or_default(), "account.gate_stop");
                self.stop_role_process(service, store, session, None, None)?;
                if let Some(agent) = &process.agent {
                    agent.gate_stopped(service, check.describe(&label));
                }
            }
        }
        Ok(())
    }
}
