//! The makers whose models a project's accounts give (strictness.md 2).

use std::collections::BTreeSet;

use crate::{
    agents::qwen,
    pick::{HOSTED_MODELS, named_reviewers},
    store::{AccountRecord, Store, StoreError},
    tasks::{independence, vendors::vendor},
    wire::{agents::AccountClient, tasks::TaskVendor},
};

/// Counted when it matters and stored nowhere. An account counts whatever its limits and its sign-in
/// are now, and a maker that nobody can tell from the model's name does not count.
pub(crate) fn makers(store: &Store, project: &str) -> Result<BTreeSet<TaskVendor>, StoreError> {
    let accounts = independence::accounts(store, project)?;
    let mut makers: BTreeSet<_> = accounts.iter().flat_map(of_account).collect();
    let by_name = |client| matches!(client, AccountClient::QwenCode | AccountClient::OpenCode2);
    if accounts.iter().any(|row| by_name(row.account.client))
        && let Some(config) = store.config_dir()
    {
        // A local model counts when the person named it for this project's reviews.
        for named in named_reviewers(config, project) {
            if by_name(named.client)
                && (accounts.iter()).any(|row| row.account.client == named.client)
            {
                makers.insert(vendor(named.client, Some(&named.model)));
            }
        }
    }
    makers.remove(&TaskVendor::Unknown);
    Ok(makers)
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
