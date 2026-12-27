//! What keeps an account from a stopped agent until a person changes it (accounts.md 5.3): its client
//! has named a key, or the installed version of the client does not tell the limits. The person
//! reads once which account it is and what to do. After another version is installed the core tries
//! again by itself.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::*;
use crate::{accounts::claude_usage::ProgramFile, notifications::stopped::NotMoved};

#[derive(Default)]
pub(in crate::pty) struct KeptOff {
    /// The client's file as it was when a stopped agent began to wait for another one.
    programs: HashMap<(String, u64), ProgramFile>,
    /// The accounts that the person has read of, each for one agent, and whether for a key.
    told: HashSet<(String, u64, String, bool)>,
}

/// The accounts that this try left out since their client has named a key.
pub(in crate::pty::lifecycle) fn named_keys(
    service: &Service,
    store: &Store,
    from: &str,
    left_out: &BTreeSet<String>,
    skipped: &[AccountMoveSkip],
) -> Result<BTreeSet<String>> {
    let refused = (skipped.iter())
        .filter(|skip| skip.reason == MoveSkipReason::BillingRouteUnknown)
        .map(|skip| &skip.account_id);
    let mut keys = BTreeSet::new();
    for id in left_out.iter().chain(refused).filter(|id| *id != from) {
        let row = store.account(id).map_err(store_failure)?;
        if row.is_some_and(|row| service.accounts.proofs.names_a_key(&row)) {
            keys.insert(id.clone());
        }
    }
    Ok(keys)
}

/// Tells the person of every such account that the agent did not go to, once for this agent. The
/// block that stands is still the one from before this try.
pub(in crate::pty::lifecycle) fn tell(
    service: &std::sync::Arc<Service>,
    store: &Store,
    role: &AdapterRole,
    (terminal, generation): (&str, u64),
    keys: &BTreeSet<String>,
    skipped: &[AccountMoveSkip],
) -> Result<()> {
    let versions =
        (skipped.iter()).filter_map(|skip| Some((&skip.account_id, Some(skip.client_version?))));
    let kept: Vec<_> = keys.iter().map(|id| (id, None)).chain(versions).collect();
    if kept.is_empty() {
        return Ok(());
    }
    let standing = store.active_move_block(terminal).map_err(store_failure)?;
    let project = store.project(&role.project_id).map_err(store_failure)?;
    for (id, version) in kept {
        let known = (standing.iter().flat_map(|block| &block.skipped)).any(|skip| {
            skip.account_id == *id
                && match version {
                    Some(_) => skip.client_version.is_some(),
                    None => skip.reason == MoveSkipReason::BillingRouteUnknown,
                }
        });
        let key = (terminal.into(), generation);
        let first = {
            let mut kept_off = service.pty.kept_off.lock().expect("kept off poisoned");
            if version.is_some()
                && !kept_off.programs.contains_key(&key)
                && let Some(program) = ProgramFile::installed(&service.platform)
            {
                kept_off.programs.insert(key, program);
            }
            let one = (terminal.into(), generation, id.clone(), version.is_none());
            kept_off.told.insert(one)
        };
        if known || !first {
            continue;
        }
        let row = store.account(id).map_err(store_failure)?;
        let label = row.as_ref().map(|row| row.account.label.as_str());
        let why = match version {
            Some(version) => NotMoved::Version(version, label),
            None => NotMoved::Key(label),
        };
        if let Some(project) = &project {
            service.notifications.not_moved(
                service,
                &why,
                (&project.name, &role.title),
                (terminal, &role.project_id),
            );
        }
    }
    Ok(())
}

/// The accounts of a standing block that wait for another version of the client, if its file is
/// another one by now. The look starts nothing, and each change of the file gives one try, which
/// asks the client for its version. After a start of the core the first look gives one too.
pub(super) fn updated(
    service: &Service,
    store: &Store,
    block: &AccountMoveBlocked,
    at: i64,
) -> Result<Vec<String>> {
    if !(block.skipped.iter()).any(|skip| skip.client_version.is_some())
        || silence::left(store, block)?
    {
        return Ok(Vec::new());
    }
    let shown = store
        .shown_move_block(block.clone())
        .map_err(store_failure)?;
    let mut accounts = Vec::new();
    for skip in shown.skipped {
        if skip.client_version.is_none() {
            continue;
        }
        let row = store.account(&skip.account_id).map_err(store_failure)?;
        // So soon after a question the client would not be asked, and the try would be for nothing.
        let asked = row
            .and_then(|row| row.limit_failure)
            .map(|(_, asked)| asked);
        if asked
            .is_some_and(|asked| at.saturating_sub(asked) < service.accounts.limits.min_interval_ms)
        {
            return Ok(Vec::new());
        }
        accounts.push(skip.account_id);
    }
    if accounts.is_empty() {
        return Ok(accounts);
    }
    // Between two versions there can be no file.
    let Some(program) = ProgramFile::installed(&service.platform) else {
        return Ok(Vec::new());
    };
    let row = super::super::terminal(store, &block.terminal_id)?;
    let mut kept_off = service.pty.kept_off.lock().expect("kept off poisoned");
    let before = (kept_off.programs).insert((row.id, row.generation), program.clone());
    Ok(if before == Some(program) {
        Vec::new()
    } else {
        accounts
    })
}
