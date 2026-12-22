//! A terminal wait owns a slot while a Tokio task watches changes and deadlines.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde_json::json;
use tokio::time::{Instant, sleep_until};

use crate::{
    ipc::{Caller, Fault},
    store::{Store, TerminalRecord},
    supervisor::{Service, now, timestamp},
    wire::{
        agents::{AccountClient, AdapterState},
        common::ErrorCode,
        control::{
            ControlCondition, ControlLaunchState, ControlMet, ControlTab, WaitArgs, WaitResult,
        },
        terminals::State,
    },
};

use super::{Manager, Result, error, internal, launch_state, rest::Rest, store_failure, terminal};

const MAX_WAITS: usize = 256;

struct Watch {
    id: String,
    generation: u64,
    after: Option<chrono::DateTime<chrono::FixedOffset>>,
}

pub(crate) struct TerminalWait {
    service: Arc<Service>,
    watch: Vec<Watch>,
    until: Vec<ControlCondition>,
    deadline: Instant,
    _slot: WaitSlot,
    _role_wait: Option<crate::tasks::wait::RoleWait>,
}

pub(crate) struct WaitSlot(Arc<AtomicUsize>);

impl Drop for WaitSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Manager {
    /// Shared admission limit for asynchronous control waits.
    pub(crate) fn wait_slot(&self) -> Result<WaitSlot> {
        self.wait_count
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_WAITS).then_some(count + 1)
            })
            .map_err(|_| Fault::TooManyRequests(MAX_WAITS as u64).into_error())?;
        Ok(WaitSlot(self.wait_count.clone()))
    }
}

impl TerminalWait {
    pub(crate) fn prepare(
        service: &Arc<Service>,
        args: &WaitArgs,
        caller: &Caller,
    ) -> Result<Self> {
        let deadline = Instant::now() + Duration::from_millis(u64::from(args.wait_ms));
        service.pty.check_stopping()?;
        let store = service.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        let mut watch = Vec::with_capacity(args.watch.len());
        let mut can_rest = false;
        for (index, target) in args.watch.iter().enumerate() {
            let row = terminal(&store, &target.terminal_id)?;
            let generation = target.generation.unwrap_or(row.generation);
            let after = target
                .after
                .as_deref()
                .map(chrono::DateTime::parse_from_rfc3339)
                .transpose()
                .map_err(|_| {
                    error(
                        ErrorCode::InvalidArgument,
                        "Invalid wait timestamp",
                        false,
                        json!({"pointer": format!("/args/watch/{index}/after")}),
                    )
                })?;
            if args.until == [ControlCondition::AtRest] {
                can_rest |= store
                    .claude_generation(&row.id, generation.min(row.generation))
                    .map_err(store_failure)?
                    .is_some_and(|adapter| adapter.binding.client == AccountClient::ClaudeCode);
            }
            watch.push(Watch {
                id: row.id,
                generation,
                after,
            });
        }
        if args.until == [ControlCondition::AtRest] && !can_rest {
            return Err(error(
                ErrorCode::Unsupported,
                "No watched client confirms rest",
                false,
                json!({"what": "at_rest"}),
            ));
        }
        Ok(Self {
            service: service.clone(),
            watch,
            until: args.until.clone(),
            deadline,
            _slot: service.pty.wait_slot()?,
            _role_wait: crate::tasks::wait::RoleWait::track(service, &store, caller)?,
        })
    }

    pub(crate) async fn finish(
        self,
        connection: crate::events::ConnectionId,
    ) -> Result<WaitResult> {
        let manager = &self.service.pty;
        let store = self.service.store_handle().ok_or_else(internal)?;
        loop {
            let changed = manager.wait_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            manager.check_stopping()?;
            if !self.service.hub.is_open(connection) {
                return Err(Fault::ShuttingDown.into_error());
            }
            let (result, next) = self.snapshot(&store.lock().expect("store poisoned"))?;
            manager.check_stopping()?;
            if !result.met.is_empty() || Instant::now() >= self.deadline {
                return Ok(result);
            }
            tokio::select! {
                _ = changed => {}
                _ = sleep_until(next) => {}
            }
        }
    }

    fn snapshot(&self, store: &Store) -> Result<(WaitResult, Instant)> {
        let clock = Instant::now();
        let mut next = self.deadline;
        let mut result = WaitResult {
            met: Vec::new(),
            tabs: Vec::with_capacity(self.watch.len()),
            as_of: timestamp(now()),
        };
        for watch in &self.watch {
            let row = terminal(store, &watch.id)?;
            let snapshot = Tab::read(&self.service.pty, store, row, watch.generation, clock)?;
            if let Some(deadline) = snapshot
                .launch_deadline
                .filter(|deadline| *deadline > clock)
            {
                next = next.min(deadline);
            }
            if snapshot.view.generation == watch.generation {
                for &condition in &self.until {
                    if let Some(at) = snapshot.evidence(condition, watch.after.as_ref()) {
                        result.met.push(ControlMet {
                            terminal_id: watch.id.clone(),
                            generation: watch.generation,
                            condition,
                            at: at.to_owned(),
                        });
                    }
                }
            }
            result.tabs.push(snapshot.view);
        }
        Ok((result, next))
    }
}

struct Tab {
    view: ControlTab,
    launch_deadline: Option<Instant>,
    ended_at: Option<String>,
    turn_at: Option<String>,
    owner_at: Option<String>,
    rest_at: Option<String>,
}

impl Tab {
    fn read(
        manager: &Manager,
        store: &Store,
        row: TerminalRecord,
        requested: u64,
        clock: Instant,
    ) -> Result<Self> {
        let generation = requested.min(row.generation);
        let previous = generation < row.generation;
        let state = if previous { State::Exited } else { row.state };
        let ended = matches!(state, State::Exited | State::Closed | State::Lost);
        let record = store
            .generation(&row.id, generation)
            .map_err(store_failure)?;
        let ended_at = ended.then(|| {
            timestamp(
                record
                    .as_ref()
                    .and_then(|record| record.ended_at)
                    .unwrap_or(row.updated_at),
            )
        });
        let process = manager
            .get(&row.id)
            .and_then(|session| session.running())
            .filter(|process| state == State::Running && process.generation == generation);
        let (launch, launch_deadline) = if let Some(process) = &process {
            let launch = process.launch.lock().expect("PTY launch poisoned");
            (
                launch.as_ref().map(|launch| launch.view(clock.into_std())),
                launch
                    .as_ref()
                    .and_then(|launch| launch.deadline())
                    .map(Instant::from_std),
            )
        } else if ended && store.role_id(&row.id).map_err(store_failure)?.is_some() {
            (record.as_ref().and_then(launch_state::exited), None)
        } else {
            (None, None)
        };
        let adapter = store
            .claude_generation(&row.id, generation)
            .map_err(store_failure)?;
        let binding = adapter.as_ref().map(|adapter| &adapter.binding);
        let agent_state = binding.map(|binding| binding.state);
        let rest = adapter
            .as_ref()
            .filter(|_| process.is_some())
            .map(|adapter| manager.role_rest(&row.id, adapter));
        let rest_at = match rest {
            Some(Rest::Ready { at, .. }) => Some(at.to_owned()),
            _ => None,
        };
        let mut turn_at = None;
        let mut owner_at = None;
        if let (Some(process), Some(binding)) = (&process, binding) {
            if binding.state == AdapterState::WaitingInput {
                turn_at = Some(binding.state_since.clone());
            }
            if binding.client == AccountClient::Codex {
                let reported = process
                    .turn_ended_at(process.writer.last_write())
                    .map(timestamp);
                turn_at = turn_at.max(reported);
            }
            if matches!(
                binding.state,
                AdapterState::WaitingApproval | AdapterState::AtLimit
            ) {
                owner_at = Some(binding.state_since.clone());
            }
        }
        let at_rest = binding
            .filter(|binding| binding.client == AccountClient::ClaudeCode)
            .map(|_| rest_at.is_some());
        Ok(Self {
            view: ControlTab {
                terminal_id: row.id,
                generation,
                state,
                agent_state,
                launch,
                at_rest,
                last_error: binding.and_then(|binding| binding.last_error.clone()),
                limit: binding.and_then(|binding| binding.limit.clone()),
            },
            launch_deadline,
            ended_at,
            turn_at,
            owner_at,
            rest_at,
        })
    }

    fn evidence(
        &self,
        condition: ControlCondition,
        after: Option<&chrono::DateTime<chrono::FixedOffset>>,
    ) -> Option<&str> {
        let evidence = match condition {
            ControlCondition::LaunchSettled => {
                return self
                    .view
                    .launch
                    .as_ref()
                    .filter(|launch| launch.state != ControlLaunchState::Spawned)
                    .map(|launch| launch.at.as_str());
            }
            ControlCondition::BriefRunning => {
                return self
                    .view
                    .launch
                    .as_ref()
                    .filter(|launch| launch.state == ControlLaunchState::BriefRunning)
                    .map(|launch| launch.at.as_str());
            }
            ControlCondition::Ended => return self.ended_at.as_deref(),
            ControlCondition::AtRest => self.rest_at.as_deref(),
            ControlCondition::TurnEnded => self.turn_at.as_deref(),
            ControlCondition::NeedsOwner => self.owner_at.as_deref(),
        };
        evidence.filter(|at| {
            after.is_none_or(|after| {
                chrono::DateTime::parse_from_rfc3339(at).is_ok_and(|at| at > *after)
            })
        })
    }
}
