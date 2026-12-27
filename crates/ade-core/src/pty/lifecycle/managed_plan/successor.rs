//! The request for work that another account takes over: a move, a failback, a recovery or a
//! restart whose own account has no room (pick.md, "The agent's own model and effort").

use super::super::roles;
use super::*;
use crate::{
    pick::{Intent, Prior, Purpose, Request, Risk, Successor, Tuple},
    wire::{agents::AdapterSessionMode, pick::DecisionResult},
};

/// The pair a role's session runs on and the agent's own one, which an earlier move may have
/// replaced.
struct Pairs {
    running: Tuple,
    own: Tuple,
}

impl Pairs {
    /// `None` for a role without a saved model: nobody knows what its client chose.
    fn of(store: &Store, role: &AdapterRole) -> Result<Option<Self>> {
        let Some(model) = &role.model else {
            return Ok(None);
        };
        let row = roles::role_terminal(store, role)?;
        let level = match role.effort.as_deref().and_then(Effort::level) {
            None => store
                .claude_generation(&row.id, row.generation)
                .map_err(store_failure)?
                .and_then(|adapter| adapter.binding.effort.as_deref().and_then(Effort::level)),
            named => named,
        };
        let running = Tuple {
            client: role.client,
            model: model.clone(),
            // Antigravity writes the effort into the model id.
            effort: level.filter(|_| role.client != AccountClient::Antigravity),
        };
        let own = before(store, role, &row)?.unwrap_or_else(|| running.clone());
        Ok(Some(Self { running, own }))
    }

    /// Whether the agent is on another model than its own.
    fn moved(&self) -> bool {
        self.running.client != self.own.client || self.running.model != self.own.model
    }

    /// The order before the table. With one model there is one pair, the agent's own.
    fn in_order(&self) -> Vec<Tuple> {
        let running = self.moved().then(|| self.running.clone());
        running.into_iter().chain([self.own.clone()]).collect()
    }

    fn request(
        self,
        role: &AdapterRole,
        kind: Kind,
        account_id: &str,
        pairs: Vec<Tuple>,
        table: bool,
        client: Option<AccountClient>,
    ) -> Request {
        let resumable = (role.session.as_ref()).is_some_and(|session| session.resumable);
        Request {
            intent: Intent::Successor(Successor {
                prior: Prior {
                    kind,
                    risk: if kind == Kind::Critical {
                        Risk::High
                    } else {
                        Risk::Medium
                    },
                    needs: BTreeSet::new(),
                    tuple: self.running,
                    tier: None,
                    account_id: account_id.into(),
                    session_verified: resumable,
                },
                own: self.own,
                pairs,
                table,
                client,
                fresh: BTreeSet::new(),
            }),
            ..by_table(role, kind, None)
        }
    }
}

/// The pair the agent had before the plan gave it the one it has. The launches of its session
/// lead back to that choice; a new session that the plan did not choose ends the search. A
/// replacement that never started has no launch here, and the role kept its pair.
fn before(store: &Store, role: &AdapterRole, row: &TerminalRecord) -> Result<Option<Tuple>> {
    for generation in (1..=row.generation).rev() {
        let made = store
            .pick_decision_of(&row.id, generation)
            .map_err(store_failure)?;
        if let Some(made) = made
            && let DecisionResult::Selected { selection } = &made.result
            && selection.tuple.client == role.client
            && Some(&selection.tuple.model) == role.model.as_ref()
            && selection.launch_effort.map(Effort::name) == role.effort.as_deref()
        {
            return Ok(made.own);
        }
        let began = store
            .claude_generation(&row.id, generation)
            .map_err(store_failure)?
            .is_some_and(|adapter| adapter.binding.session_mode == AdapterSessionMode::New);
        if began {
            break;
        }
    }
    Ok(None)
}

/// The same work by the kind's table alone, for a role that has no pair of its own.
fn by_table(role: &AdapterRole, kind: Kind, client: Option<AccountClient>) -> Request {
    Request {
        purpose: Purpose::Move,
        ..named_start(&role.project_id, kind, false, Asks::within(client))
    }
}

/// The client that a person chose for the role, whatever client it runs on now (pick.md, "The
/// client a person chose").
pub(in crate::pty::lifecycle) fn chosen_client(
    store: &Store,
    role: &AdapterRole,
) -> Result<Option<AccountClient>> {
    match &role.terminal_id {
        Some(terminal) => store.chosen_client(terminal).map_err(store_failure),
        None => Ok(None),
    }
}

/// Another account for work that leaves this one: a move at a limit or a gate, a recovery, or a
/// restart without room on the session's own account.
pub(in crate::pty::lifecycle) fn successor(
    store: &Store,
    role: &AdapterRole,
    kind: Kind,
    account_id: &str,
) -> Result<Request> {
    let client = chosen_client(store, role)?;
    Ok(match Pairs::of(store, role)? {
        Some(pairs) => {
            let order = pairs.in_order();
            pairs.request(role, kind, account_id, order, true, client)
        }
        None => by_table(role, kind, client),
    })
}

/// Back to the account the agent left with this generation, and the accounts of the plan that this
/// leaves out. `None` when no pair of the agent belongs there, or a person has chosen another client
/// since.
pub(in crate::pty::lifecycle) fn failback(
    store: &Store,
    plan: &EffectiveAccountPlan,
    role: &AdapterRole,
    kind: Kind,
    account_id: &str,
    check: &super::super::gates::Failback,
) -> Result<Option<(Request, BTreeSet<String>)>> {
    let left = check.account.as_str();
    let generation = check.left;
    let everywhere = BTreeSet::new();
    let left_client = store
        .account(left)
        .map_err(store_failure)?
        .map(|row| row.account.client);
    let client = chosen_client(store, role)?;
    if client.is_some() && client != left_client {
        return Ok(None);
    }
    if check.cut_turn {
        let Some(client) = left_client else {
            return Ok(None);
        };
        let row = roles::role_terminal(store, role)?;
        let Some(departed) = store
            .claude_generation(&row.id, generation)
            .map_err(store_failure)?
        else {
            return Ok(None);
        };
        let model = departed
            .observed_model
            .as_deref()
            .or(departed.binding.model.as_deref());
        let effort = departed.binding.effort.as_deref().and_then(Effort::level);
        let request = Request {
            purpose: Purpose::Move,
            ..named_start(
                &role.project_id,
                kind,
                false,
                Asks {
                    client,
                    client_chosen: true,
                    model,
                    effort: effort.filter(|_| model.is_some()),
                },
            )
        };
        return Ok(Some((request, others(plan, left))));
    }
    let Some(pairs) = Pairs::of(store, role)? else {
        return Ok(Some((by_table(role, kind, client), everywhere)));
    };
    let fits = |pair: &&Tuple| Some(pair.client) == left_client;
    let moved = pairs.moved();
    let Some(pair) = [&pairs.own, &pairs.running].into_iter().find(fits).cloned() else {
        // An agent that ran there without a model left the account on one nobody recorded.
        let row = roles::role_terminal(store, role)?;
        let unnamed = store
            .claude_generation(&row.id, generation)
            .map_err(store_failure)?
            .is_some_and(|adapter| adapter.binding.model.is_none());
        return Ok(unnamed.then(|| (by_table(role, kind, client), everywhere)));
    };
    let request = pairs.request(role, kind, account_id, vec![pair], false, client);
    let excluded = if moved {
        // The plan's order says nothing about an agent that is on another model for now.
        others(plan, left)
    } else {
        everywhere
    };
    Ok(Some((request, excluded)))
}

/// Whether the model a failback would return to is overloaded. The return is worth no failed turn,
/// so it keeps its one chance until the block ends.
pub(in crate::pty::lifecycle) fn failback_overloaded_until(
    store: &Store,
    plan: &EffectiveAccountPlan,
    role: &AdapterRole,
    account_id: &str,
    check: &super::super::gates::Failback,
) -> Result<Option<i64>> {
    let back = failback(store, plan, role, kind(role), account_id, check)?;
    let pair = (back.as_ref()).and_then(|(request, _)| request.pairs().first());
    match pair {
        Some(pair) => overloaded_until(store, pair),
        None => Ok(None),
    }
}

/// When the model of the role's session may have capacity again, while it is blocked. Without a
/// saved model nobody knows which one its client runs.
pub(in crate::pty::lifecycle) fn running_overloaded(
    store: &Store,
    role: &AdapterRole,
) -> Result<Option<i64>> {
    match Pairs::of(store, role)? {
        Some(pairs) => overloaded_until(store, &pairs.running),
        None => Ok(None),
    }
}

/// This account cannot take the session over, so the work would start a new one there, and what
/// keeps new sessions out counts. `false` when the choice already said so.
pub(in crate::pty::lifecycle) fn start_fresh_on(request: &mut Request, chosen: &Pick) -> bool {
    match &mut request.intent {
        Intent::Successor(successor) if chosen.selected.session != pick::SessionUse::New => {
            successor.fresh.insert(chosen.selected.account_id.clone())
        }
        _ => false,
    }
}
