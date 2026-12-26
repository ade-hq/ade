//! The makers whose models a project's accounts give (strictness.md 2).

use std::collections::BTreeSet;

use crate::{
    accounts::gate::HOSTED_MODELS,
    agents::qwen,
    pick::named_reviewers,
    store::{AccountRecord, Store, StoreError},
    tasks::{independence, vendors::vendor},
    wire::{agents::AccountClient, tasks::TaskVendor},
};

/// Counted when it matters and stored nowhere. An account counts whatever its limits and its sign-in
/// are now, and a maker that nobody can tell from the model's name does not count.
pub(crate) fn makers(store: &Store, project: &str) -> Result<BTreeSet<TaskVendor>, StoreError> {
    let accounts = independence::accounts(store, project)?;
    let makers = by_account(store, project, &accounts);
    Ok(makers.into_iter().flatten().collect())
}

/// The known makers of each of these accounts of the project.
pub(crate) fn by_account(
    store: &Store,
    project: &str,
    accounts: &[AccountRecord],
) -> Vec<BTreeSet<TaskVendor>> {
    let by_name = |client| matches!(client, AccountClient::QwenCode | AccountClient::OpenCode2);
    // A local model counts when the person named it for this project's reviews.
    let named = if accounts.iter().any(|row| by_name(row.account.client)) {
        (store.config_dir()).map_or_else(Vec::new, |config| named_reviewers(config, project))
    } else {
        Vec::new()
    };
    let of = |row: &AccountRecord| {
        let client = row.account.client;
        let mut makers: BTreeSet<_> = of_account(row).into_iter().collect();
        makers.extend(
            (named.iter())
                .filter(|named| by_name(client) && named.client == client)
                .map(|named| vendor(client, Some(&named.model))),
        );
        makers.remove(&TaskVendor::Unknown);
        makers
    };
    accounts.iter().map(of).collect()
}

fn of_account(row: &AccountRecord) -> Vec<TaskVendor> {
    let client = row.account.client;
    let mut makers = vec![vendor(client, None)];
    match client {
        AccountClient::Antigravity => {
            let hosted = (row.account.limits.iter())
                .flat_map(|reading| &reading.windows)
                .any(|window| window.name.starts_with(HOSTED_MODELS));
            makers.extend(hosted.then_some(TaskVendor::Anthropic));
        }
        AccountClient::QwenCode => {
            let models = qwen::served_elsewhere(row.canonical.as_path());
            makers.extend(models.iter().map(|model| vendor(client, Some(model))));
        }
        AccountClient::ClaudeCode | AccountClient::Codex | AccountClient::OpenCode2 => {}
    }
    makers
}

#[cfg(test)]
mod tests;
