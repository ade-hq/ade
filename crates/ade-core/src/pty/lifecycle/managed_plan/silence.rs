//! An agent that a gate stopped, and that no other account took only because its client did not say
//! who is signed in (accounts.md 5.3). The role's recovery asks again by itself; without one the
//! core asks for an hour, or once more where the client gets no question but the bare status, and
//! then tells the person and whoever gave out the work.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::{
    accounts::claude_usage::gets_no_numbers,
    supervisor::{duty, timestamp},
    wire::{
        accounts::{SignInQuestion, UnansweredSignIn},
        events::SubscriptionData,
        terminals::State,
    },
};

pub(super) const DETAIL: &str =
    "The client of the account that could take this agent did not say who is signed in";

/// When the client is asked again, counted from its first silence. The last one ends the wait.
#[cfg(not(test))]
const ASKS_MS: [i64; 6] = [60_000, 360_000, 1_260_000, 2_160_000, 3_060_000, 3_600_000];
#[cfg(test)]
const ASKS_MS: [i64; 3] = [3_000, 6_000, 12_000];
const LAST_MS: i64 = ASKS_MS[ASKS_MS.len() - 1];

/// The one more question where the client gets no other than the bare status, which can cost a
/// sign-in that is being renewed. The reading there grows old, since nobody can ask for a new one,
/// so it comes soon.
#[cfg(not(test))]
const ONCE_MS: [i64; 1] = [60_000];
#[cfg(test)]
const ONCE_MS: [i64; 1] = [6_000];

/// How long a try can take. The next time is written before the try, so that neither a try without
/// a result nor a restart of the core loses the wait or asks sooner. A core that starts again within
/// the try asks once more at that time.
#[cfg(not(test))]
const TRY_MS: i64 = 300_000;
#[cfg(test)]
const TRY_MS: i64 = 6_000;

fn since(skip: &AccountMoveSkip) -> Option<i64> {
    let unanswered = skip.unanswered.as_ref()?;
    parse_limit_timestamp(&unanswered.since)
}

/// The question that a core before this one put and that no answer came to: adehq was closed
/// meanwhile. `Some(true)`: it already stood in for another one that was cut off so. A record of an
/// adehq that did not note who asks shows it by its time alone.
fn cut_off(skip: &AccountMoveSkip, core: &str) -> Option<bool> {
    let unanswered = skip.unanswered.as_ref()?;
    let until = parse_limit_timestamp(skip.until.as_deref()?)?;
    match &unanswered.asking {
        Some(asking) => (asking.core != core).then_some(asking.repeats),
        None => (until > since(skip)?.saturating_add(ONCE_MS[0]) && !is_an_ask(skip, until))
            .then_some(false),
    }
}

/// Whether `until` is a time of `ASKS_MS`, so that no question was put for it yet.
fn is_an_ask(skip: &AccountMoveSkip, until: i64) -> bool {
    since(skip)
        .is_some_and(|first| (ASKS_MS.iter()).any(|after| first.saturating_add(*after) == until))
}

/// Gives each silent account its next question. `asked`: those whose client said nothing when it
/// was asked who is signed in, `true` for one that is asked only once more. One whose old reading
/// could not be renewed, since the client did not answer, is silent too. `keys`: those whose client
/// named a key, which is an answer. `left_out`: those that the try did not look at, where nobody has
/// been told of an end yet. An account that is only unread has times of its own (`unread::count`).
/// Whether the last question or look has passed, and nothing else brings a try.
pub(in crate::pty::lifecycle) fn mark(
    store: &Store,
    role: &str,
    (terminal, generation): (&str, u64),
    asked: BTreeMap<String, bool>,
    keys: &BTreeSet<String>,
    (left_out, end_told, core): (&BTreeSet<String>, bool, &str),
    skipped: &mut Vec<AccountMoveSkip>,
) -> Result<bool> {
    let ended = store
        .generation(terminal, generation)
        .map_err(store_failure)?;
    let by_itself = match &ended {
        Some(ended) => duty::brings_back(store, role, ended).map_err(store_failure)?,
        None => true,
    };
    if by_itself {
        return Ok(false);
    }
    let standing = store.active_move_block(terminal).map_err(store_failure)?;
    let before = |account: &str| {
        let mut skips = standing.iter().flat_map(|block| &block.skipped);
        skips.find(|skip| skip.account_id == account)
    };
    let mut silent = asked;
    for skip in skipped.iter() {
        // The end of a kept reserve has times of its own.
        let of_a_reserve = before(&skip.account_id).map_or(skip.until.is_some(), |before| {
            before.unanswered.is_none() && (skip.until.is_some() || before.unread_since.is_some())
        });
        if !of_a_reserve && crate::accounts::moves::unanswered(store, skip, None)? {
            silent.entry(skip.account_id.clone()).or_insert(false);
        }
    }
    // The one further question ends the wait, whatever it found: its answer let nobody start, or the
    // reading had grown too old for a move, and nobody can ask there for a new one.
    let mut over = false;
    for known in standing.iter().flat_map(|block| &block.skipped) {
        let id = &known.account_id;
        // Its last question passed while another account's time was still to come.
        let untold = known.unanswered.is_some() && known.until.is_none() && left_out.contains(id);
        let waits = known.unanswered.is_some() && known.until.is_some();
        if (waits || untold) && keys.contains(id) {
            over = true;
            skipped.retain(|skip| skip.account_id != *id);
            skipped.push(AccountMoveSkip {
                account_id: id.clone(),
                reason: MoveSkipReason::BillingRouteUnknown,
                until: None,
                unanswered: None,
                asked: None,
                client_version: None,
                unread_since: None,
            });
            continue;
        }
        if untold {
            over = true;
            skipped.push(known.clone());
            continue;
        }
        // Another account's try came first. The question that was cut off keeps the time that it is
        // put again.
        if cut_off(known, core) == Some(false) && !silent.contains_key(id) && asked_once(store, id)?
        {
            skipped.retain(|skip| skip.account_id != *id);
            skipped.push(known.clone());
            continue;
        }
        let another_version =
            |skip: &AccountMoveSkip| skip.account_id == *id && skip.client_version.is_some();
        if skipped.iter().any(another_version) {
            continue;
        }
        // An account without a reading gets a time too (`move_skips`), which brings no new one here.
        let of_its_own = |skip: &AccountMoveSkip| {
            skip.account_id == *id
                && skip.until.is_some()
                && skip.reason != MoveSkipReason::ReadingUnknown
        };
        if waits && !skipped.iter().any(of_its_own) {
            let account = store.account(id).map_err(store_failure)?;
            if account.is_some_and(|account| gets_no_numbers(&account)) {
                silent.insert(id.clone(), true);
            }
        }
    }
    let at = now();
    skipped.retain(|skip| !silent.contains_key(&skip.account_id));
    for (account_id, once) in silent {
        let Some(row) = store.account(&account_id).map_err(store_failure)? else {
            continue;
        };
        // The clock can have been set back since.
        let first = (before(&account_id).and_then(since)).map_or(at, |first| first.min(at));
        let asks: &[i64] = if once || gets_no_numbers(&row) {
            &ONCE_MS
        } else {
            &ASKS_MS
        };
        let next = (asks.iter())
            .map(|after| first.saturating_add(*after))
            .find(|next| *next > at);
        over |= next.is_none();
        skipped.push(AccountMoveSkip {
            account_id,
            reason: MoveSkipReason::ReadingUnknown,
            until: next.map(timestamp),
            asked: None,
            unanswered: Some(UnansweredSignIn {
                client: row.account.client,
                since: timestamp(first),
                asking: None,
            }),
            client_version: None,
            unread_since: None,
        });
    }
    over |= super::unread::count(store, terminal, end_told, skipped)?;
    Ok(over && !brings_a_try(skipped))
}

pub(super) fn brings_a_try(skipped: &[AccountMoveSkip]) -> bool {
    (skipped.iter()).any(|skip| gives_a_try(skip) && skip.until.is_some())
}

/// What a standing block with silent accounts needs now.
pub(super) enum Due {
    Nothing,
    /// These accounts are asked now.
    Asks(Vec<String>),
    /// The project does not move its agents any more.
    Stops,
    /// The hour has passed, as while the core did not run: nobody is started after it.
    Over,
}

/// Whether the agent is not the core's to ask for any more: a person has stopped it since, or its
/// recovery is on by now and asks by itself.
pub(super) fn left(store: &Store, block: &AccountMoveBlocked) -> Result<bool> {
    let row = super::super::terminal(store, &block.terminal_id)?;
    let mark = store
        .recovery_mark(&row.id, row.generation)
        .map_err(store_failure)?;
    if mark.stop.is_some() {
        return Ok(true);
    }
    let ended = store
        .generation(&row.id, row.generation)
        .map_err(store_failure)?;
    match (&block.role_id, ended) {
        (Some(role), Some(ended)) => duty::brings_back(store, role, &ended).map_err(store_failure),
        _ => Ok(false),
    }
}

/// Whether the recovery has taken the agent over since. It asks by itself who is signed in, and
/// says itself what it waits for: nothing of these questions, nor of their end, stands beside it.
pub(super) fn recovers(store: &Store, block: &AccountMoveBlocked) -> Result<bool> {
    if !block.skipped.iter().any(|skip| skip.unanswered.is_some()) {
        return Ok(false);
    }
    let Some(role) = &block.role_id else {
        return Ok(false);
    };
    let row = super::super::terminal(store, &block.terminal_id)?;
    let mark = store
        .recovery_mark(&row.id, row.generation)
        .map_err(store_failure)?;
    let ended = store
        .generation(&row.id, row.generation)
        .map_err(store_failure)?;
    match ended {
        Some(ended) if mark.stop.is_none() => {
            duty::brings_back(store, role, &ended).map_err(store_failure)
        }
        _ => Ok(false),
    }
}

/// Whether an account is asked only once more after its first silence.
fn asked_once(store: &Store, account: &str) -> Result<bool> {
    let row = store.account(account).map_err(store_failure)?;
    Ok(row.is_some_and(|row| gets_no_numbers(&row)))
}

/// The silent accounts that a try for these others leaves out: each question there can cost a
/// sign-in, and their one more look has a time of its own.
pub(super) fn asked_later(
    store: &Store,
    block: &AccountMoveBlocked,
    tried: &BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    let mut later = BTreeSet::new();
    for skip in &block.skipped {
        let id = &skip.account_id;
        if skip.unanswered.is_some() && !tried.contains(id) && asked_once(store, id)? {
            later.insert(id.clone());
        }
    }
    Ok(later)
}

/// Looks at the times of a block and writes the next ones into it. `another`: a try is due already.
pub(super) fn due(
    store: &Store,
    core: &str,
    block: &mut AccountMoveBlocked,
    another: bool,
    at: i64,
) -> Result<Due> {
    let waits = |skip: &AccountMoveSkip| skip.unanswered.is_some() && skip.until.is_some();
    if !block.skipped.iter().any(waits) {
        return Ok(Due::Nothing);
    }
    let shown = store
        .shown_move_block(block.clone())
        .map_err(store_failure)?;
    let left = left(store, block)?;
    let mut asks = Vec::new();
    let (mut stops, mut over) = (false, false);
    for (skip, shown) in block.skipped.iter_mut().zip(shown.skipped) {
        if !waits(skip) {
            continue;
        }
        let first = since(skip).unwrap_or(at);
        let until = skip.until.as_deref().and_then(parse_limit_timestamp);
        let hour_over = first.saturating_add(LAST_MS + TRY_MS);
        let cut = cut_off(skip, core);
        let once = asked_once(store, &skip.account_id)?;
        if left || shown.until.is_none() {
            skip.until = None;
            stops = true;
        } else if at >= hour_over || cut.is_some() && until.is_some_and(|until| until >= hour_over)
        {
            // No question is put at a time after the hour, so none is named either.
            skip.until = None;
            over = true;
        } else if cut == Some(true) && once {
            // Its repeat was cut off too, and there is no other one.
            if !another {
                skip.until = None;
                over = true;
            }
        } else if until.is_none_or(|until| until <= at || until > at.saturating_add(LAST_MS)) {
            // Only a question that was put writes a time after that of the one more look. This core
            // has put it and got no result.
            let put = until.is_some_and(|until| until > first.saturating_add(ONCE_MS[0]));
            if cut.is_none() && put && once {
                if !another {
                    skip.until = None;
                    over = true;
                }
                continue;
            }
            skip.until = Some(timestamp(at.saturating_add(TRY_MS)));
            if let Some(unanswered) = &mut skip.unanswered {
                unanswered.asking = Some(SignInQuestion {
                    core: core.into(),
                    repeats: cut.is_some(),
                });
            }
            asks.push(skip.account_id.clone());
        }
    }
    Ok(if !asks.is_empty() {
        Due::Asks(asks)
    } else if over && !brings_a_try(&block.skipped) {
        Due::Over
    } else if stops || over {
        Due::Stops
    } else {
        Due::Nothing
    })
}

/// The questions are over: one new block says so, and with it whoever gave out the work hears of it
/// once, and the person too where the client stayed silent to the end.
pub(in crate::pty::lifecycle) fn end(
    service: &std::sync::Arc<Service>,
    store: &mut Store,
    role: &AdapterRole,
    generation: u64,
    from: &str,
    skipped: Vec<AccountMoveSkip>,
) -> Result<()> {
    let row = super::super::roles::role_terminal(store, role)?;
    if row.generation != generation || !matches!(row.state, State::Exited | State::Lost) {
        return Ok(());
    }
    let client = (skipped.iter())
        .find_map(|skip| skip.unanswered.as_ref())
        .map(|unanswered| unanswered.client);
    let unread = (skipped.iter()).find(|skip| super::unread::over(skip));
    let unread = unread.map(|skip| store.account(&skip.account_id).map_err(store_failure));
    let unread = unread.transpose()?;
    let detail = match client {
        Some(_) => DETAIL,
        None if unread.is_some() => super::unread::DETAIL,
        None => "The client of the account that could take this agent works on a key there",
    };
    let at = now();
    store.clear_move_block(&row.id, at).map_err(store_failure)?;
    let block = AccountMoveBlocked {
        block_id: uuid::Uuid::now_v7().to_string(),
        terminal_id: row.id.clone(),
        role_id: Some(role.id.clone()),
        client: role.client,
        from_account_id: from.into(),
        evidence: AccountMoveEvidence {
            signal: MoveSignal::Slowed,
            detail: detail.into(),
            reading: None,
        },
        skipped,
        created_at: timestamp(at),
    };
    store
        .record_move_block(&block, &role.id, at)
        .map_err(store_failure)?;
    crate::tasks::ended::no_account(
        service,
        store,
        &role.id,
        (&row.id, generation),
        Some(&block),
        true,
        at,
    )?;
    let project = store.project(&role.project_id).map_err(store_failure)?;
    if let Some(project) = project {
        let agent = (project.name.as_str(), role.title.as_str());
        let tab = (row.id.as_str(), role.project_id.as_str());
        let notifications = &service.notifications;
        if let Some(client) = client {
            notifications.sign_in_unanswered(service, client, agent, tab);
        } else if let Some(account) = unread {
            let label = account.as_ref().map(|row| row.account.label.as_str());
            notifications.limits_unknown(service, label, agent, tab);
        }
    }
    service.hub.publish(
        SubscriptionData::AccountMoveBlocked { block },
        row.project_id.clone(),
    );
    service.pty.publish_updated(service, store, row)
}

/// The same for a block that nobody tries any more.
pub(super) fn end_block(
    service: &std::sync::Arc<Service>,
    store: &mut Store,
    block: AccountMoveBlocked,
) -> Result<()> {
    let role = match &block.role_id {
        Some(role) => store.role(role).map_err(store_failure)?,
        None => None,
    };
    let row = super::super::terminal(store, &block.terminal_id)?;
    let Some(role) = role.filter(|_| matches!(row.state, State::Exited | State::Lost)) else {
        // Without an agent to start nobody has to hear of it, and nothing asks again.
        return store.update_move_block_skips(&block).map_err(store_failure);
    };
    let from = block.from_account_id;
    end(service, store, &role, row.generation, &from, block.skipped)
}
