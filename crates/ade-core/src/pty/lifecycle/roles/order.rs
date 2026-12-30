//! Starts one after another (accounts.md 3.4). A client that is asked can stay silent for a long
//! time, so a start asks it without the project's order and keeps only the turn of its own agent.
//! With the order again it goes on only if what it had read still stands.
use std::collections::HashMap;

use super::*;

/// What the order keeps of an agent. What an agent at work changes all the time is not part of it: the
/// numbers of its use, its unread mail and the state of its session, which every start checks itself.
pub(in crate::pty::lifecycle) struct Basis {
    role: AdapterRole,
    session: Option<(AccountClient, Option<String>)>,
    tab: (String, u64, Option<i64>),
    /// `None` before the start has looked for it.
    place: Option<(ade_platform::CanonicalPath, Option<String>)>,
    choice: Option<(AccountClient, String)>,
    client: Option<AccountClient>,
    stops: u64,
    registered: bool,
    /// A staged role already has a saved identity, even before its first admission.
    pub(super) saved_role: bool,
}

impl Basis {
    pub(in crate::pty::lifecycle) fn read(
        manager: &Manager,
        store: &Store,
        role: &AdapterRole,
        row: &TerminalRecord,
        location: &Location,
        registered: bool,
    ) -> Result<Self> {
        let place = (location.cwd.clone(), location.worktree.clone());
        Ok(Self {
            place: Some(place),
            ..Self::of(manager, store, role, Some(row), registered)?
        })
    }

    /// `row`: its tab, if it has one.
    fn of(
        manager: &Manager,
        store: &Store,
        role: &AdapterRole,
        row: Option<&TerminalRecord>,
        registered: bool,
    ) -> Result<Self> {
        let session = role.session.as_ref();
        let session = session.map(|session| (session.client, session.id.clone()));
        let role = AdapterRole {
            refused_starts: Vec::new(),
            session: None,
            history: Vec::new(),
            state: AdapterRoleState::NeverStarted,
            usage: None,
            unread_mail: false,
            unread_mail_count: None,
            updated_at: String::new(),
            ..role.clone()
        };
        let known = row.filter(|row| row.generation != 0);
        Ok(Self {
            tab: row
                .map(|row| (row.id.clone(), row.generation, row.closed_at))
                .unwrap_or_default(),
            place: None,
            choice: store.role_choice(&role.id).map_err(store_failure)?,
            client: match known {
                Some(row) => store.chosen_client(&row.id).map_err(store_failure)?,
                None => None,
            },
            stops: match known {
                Some(row) => manager.session(row)?.stops(),
                None => 0,
            },
            registered,
            saved_role: registered,
            session,
            role,
        })
    }

    /// Whether the start may go on with what it has chosen.
    pub(in crate::pty::lifecycle) fn stands(self, now: &Self) -> Result<()> {
        let mut before = self.role;
        let mut tab = self.tab;
        if !self.registered && !now.registered {
            // Each reading makes a new agent anew.
            before.id.clone_from(&now.role.id);
            before.created_at.clone_from(&now.role.created_at);
        }
        if tab.1 == 0 && now.tab.1 == 0 {
            // So is a tab that no process has had yet, also of a saved role.
            tab.0.clone_from(&now.tab.0);
        }
        let same = before == now.role
            && self.session == now.session
            && tab == now.tab
            && self.place == now.place
            && self.choice == now.choice
            && self.client == now.client;
        if same { Ok(()) } else { Err(changed()) }
    }
}

/// The agent as a request read it first. The request can choose again several times, and a stop or a
/// removal that came since then wins over every later attempt too.
#[derive(Clone, Default)]
pub(in crate::pty) struct First(Option<Found>);

#[derive(Clone)]
struct Found {
    /// The saved agent; `None` when the request makes a new one.
    role: Option<String>,
    tab: String,
    stops: u64,
}

impl First {
    /// Asked at every reading of the agent.
    pub(in crate::pty::lifecycle) fn holds(&mut self, now: &Basis) -> Result<()> {
        let role = now.saved_role.then_some(&now.role.id);
        self.compare(role, &now.tab.0, now.stops)
    }

    /// The same for a saved agent before something else is waited for: its package, which takes
    /// minutes, or the answer about extra charges. A stop or a removal wins over the start then too.
    /// `row`: its tab, if it has one.
    pub(in crate::pty::lifecycle) fn sees(
        &mut self,
        manager: &Manager,
        store: &Store,
        role: &AdapterRole,
        row: Option<&TerminalRecord>,
    ) -> Result<Basis> {
        let now = Basis::of(manager, store, role, row, true)?;
        self.holds(&now)?;
        Ok(now)
    }

    fn compare(&mut self, role: Option<&String>, tab: &str, stops: u64) -> Result<()> {
        let first = self.0.get_or_insert_with(|| Found {
            role: role.cloned(),
            tab: tab.to_owned(),
            stops,
        });
        if let Some(removed) = first.role.as_ref().filter(|first| Some(*first) != role) {
            return Err(not_found("role", removed));
        }
        // A tab that has come since then counts its stops from nothing.
        let before = if first.tab == tab { first.stops } else { 0 };
        if before != stops {
            return Err(error(
                ErrorCode::Interrupted,
                "The agent was stopped before it started",
                false,
                json!({"phase": "checking"}),
            ));
        }
        Ok(())
    }
}

const CHANGED: &str = "changed_while_asked";

fn changed() -> Failure {
    error(
        ErrorCode::Conflict,
        "The agent changed while its client was asked",
        true,
        json!({"reason": CHANGED}),
    )
}

/// Nothing was started: the start chooses again by what stands now.
pub(in crate::pty::lifecycle) fn changed_while_asked(cause: &Failure) -> bool {
    cause.code == ErrorCode::Conflict && cause.details.get("reason") == Some(&json!(CHANGED))
}

/// A person's press that starts an agent, from its first question until its answer.
pub(in crate::pty::lifecycle) struct PersonsPress {
    presses: Arc<Mutex<HashMap<String, uuid::Uuid>>>,
    agent: String,
    operation: uuid::Uuid,
}

impl Drop for PersonsPress {
    fn drop(&mut self) {
        let mut presses = self.presses.lock().expect("presses poisoned");
        if presses.get(&self.agent) == Some(&self.operation) {
            presses.remove(&self.agent);
        }
    }
}

impl Manager {
    /// Another press of a person for the same agent gets its answer at once: the first one can wait
    /// for a client, and a second question would only make the person wait again. Not while a package
    /// is downloaded: the person can start the agent in its terminal beside that. A repeat of the
    /// same operation goes on to its receipt, whose result is given if it has one.
    pub(in crate::pty::lifecycle) fn begin_press(
        &self,
        store: &SharedStore,
        receipt: &Receipt,
        (project, key): (&str, &str),
        press: &mut Option<PersonsPress>,
    ) -> Result<Option<JsonObject>> {
        if press.is_some() || !is_person(&receipt.request.principal) {
            return Ok(None);
        }
        let operation = receipt.request.op_id;
        let agent = format!("{project}/{key}");
        {
            let mut presses = self.presses.lock().expect("presses poisoned");
            match presses.get(&agent) {
                None => {
                    presses.insert(agent.clone(), operation);
                    *press = Some(PersonsPress {
                        presses: Arc::clone(&self.presses),
                        agent,
                        operation,
                    });
                    return Ok(None);
                }
                Some(first) if *first == operation => return Ok(None),
                Some(_) => {}
            }
        }
        match receipt.check(&*store.lock().expect("store poisoned"))? {
            Some(result) => Ok(Some(result)),
            None => Err(error(
                ErrorCode::OpInProgress,
                "Another press already starts this agent",
                true,
                json!({"reason": "start_under_way"}),
            )),
        }
    }

    /// A stop ends the press under way, so the next one is not told to wait for it.
    pub(in crate::pty::lifecycle) fn end_press(&self, role: &AdapterRole) {
        let mut presses = self.presses.lock().expect("presses poisoned");
        presses.remove(&format!("{}/{}", role.project_id, role.key));
    }

    /// The turn of one agent among its own starts. It is taken before the project's order, never
    /// within it.
    pub(in crate::pty::lifecycle) fn role_turn(&self, project: &str, key: &str) -> Arc<Mutex<()>> {
        self.project_role_operations(&format!("{project}/{key}"))
    }

    #[cfg(test)]
    pub(crate) fn test_role_turn_is_held(&self, project: &str, key: &str) -> bool {
        matches!(
            self.role_turn(project, key).try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        )
    }

    /// The answer to a request that ended with `cause` before it was admitted. `seen`: the agent as
    /// it was when a client was asked, if the request has not looked at it since. A refusal for an
    /// agent that a person has stopped or removed meanwhile would offer them a start that they have
    /// ended, and one for another setup is no answer to the present one.
    pub(in crate::pty::lifecycle) fn refused_after_question(
        &self,
        store: &SharedStore,
        first: &mut First,
        seen: Option<Basis>,
        cause: Failure,
    ) -> Failure {
        // Nobody can stop an agent that only this request knows.
        let Some(before) = seen.filter(|seen| seen.registered) else {
            return cause;
        };
        let operations = self.project_role_operations(&before.role.project_id);
        let _order = operations.lock().expect("role operations poisoned");
        let store = store.lock().expect("store poisoned");
        let look = || -> Result<()> {
            let id = &before.role.id;
            let role = live_role(&store, id)?;
            if role.removed_at.is_some() {
                return Err(not_found("role", id));
            }
            let tab = role.terminal_id.as_ref();
            let row = tab.and_then(|_| role_terminal(&store, &role).ok());
            let mut now = first.sees(self, &store, &role, row.as_ref())?;
            // The next attempt looks for the place itself.
            now.place.clone_from(&before.place);
            before.stands(&now)
        };
        look().err().unwrap_or(cause)
    }
}
