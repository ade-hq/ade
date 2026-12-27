//! Starts one after another (accounts.md 3.4). A client that is asked can stay silent for a long
//! time, so a start asks it without the project's order and keeps only the turn of its own agent.
//! With the order again it goes on only if what it had read still stands.
use super::*;

/// What the order keeps of an agent. What an agent at work changes all the time is not part of it: the
/// numbers of its use, its unread mail and the state of its session, which every start checks itself.
pub(in crate::pty::lifecycle) struct Basis {
    role: AdapterRole,
    session: Option<(AccountClient, Option<String>)>,
    tab: (String, u64, Option<i64>),
    place: (ade_platform::CanonicalPath, Option<String>),
    choice: Option<(AccountClient, String)>,
    client: Option<AccountClient>,
    stops: u64,
    registered: bool,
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
        let session = role.session.as_ref();
        let session = session.map(|session| (session.client, session.id.clone()));
        let role = AdapterRole {
            session: None,
            history: Vec::new(),
            state: AdapterRoleState::NeverStarted,
            usage: None,
            unread_mail: false,
            unread_mail_count: None,
            updated_at: String::new(),
            ..role.clone()
        };
        let known = row.generation != 0;
        Ok(Self {
            tab: (row.id.clone(), row.generation, row.closed_at),
            place: (location.cwd.clone(), location.worktree.clone()),
            choice: store.role_choice(&role.id).map_err(store_failure)?,
            client: if known {
                store.chosen_client(&row.id).map_err(store_failure)?
            } else {
                None
            },
            stops: stops(manager, row)?,
            registered,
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

fn stops(manager: &Manager, row: &TerminalRecord) -> Result<u64> {
    if row.generation == 0 {
        return Ok(0);
    }
    Ok(manager.session(row)?.stops())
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
        let role = now.registered.then_some(&now.role.id);
        self.compare(role, &now.tab.0, now.stops)
    }

    /// The same for a saved agent before something else is waited for: its package, which takes
    /// minutes, or the answer about extra charges. A stop or a removal wins over the start then too.
    /// `row`: its tab, if it has one.
    pub(in crate::pty::lifecycle) fn sees(
        &mut self,
        manager: &Manager,
        role: &AdapterRole,
        row: Option<&TerminalRecord>,
    ) -> Result<()> {
        let (tab, stops) = match row {
            Some(row) => (row.id.as_str(), stops(manager, row)?),
            None => ("", 0),
        };
        self.compare(Some(&role.id), tab, stops)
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

impl Manager {
    /// The turn of one agent among its own starts. It is taken before the project's order, never
    /// within it.
    pub(in crate::pty::lifecycle) fn role_turn(&self, project: &str, key: &str) -> Arc<Mutex<()>> {
        self.project_role_operations(&format!("{project}/{key}"))
    }
}
