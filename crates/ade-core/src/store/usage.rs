//! Usage ledger reads and generation totals (adapters §7–8).

use std::sync::Arc;

use rusqlite::{Row, params};

use super::{
    Millis, Store, StoreError,
    entities::{enum_text, from_text, read_many, read_one, sqlite_integer, unsigned},
};
use crate::{
    supervisor::timestamp,
    wire::agents::{AccountClient, AdapterTokens, UsageArgs, UsageBucket, UsageKey, UsageResult},
};

/// What one commit of usage buckets changed (usage.md 5.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UsageCommit {
    pub(crate) project_id: String,
    pub(crate) first_hour: Millis,
    pub(crate) last_hour: Millis,
    /// The account of the changed buckets; none when the generation had no account.
    pub(crate) account_id: Option<String>,
}

/// Called after a commit of usage buckets, with the store's lock held.
pub(crate) type UsageSink = Arc<dyn Fn(UsageCommit) + Send + Sync>;

/// One bucket of the ledger as the usage views read it.
#[derive(Debug, Clone)]
pub(crate) struct LedgerRow {
    pub(crate) hour: Millis,
    pub(crate) project_id: String,
    pub(crate) role_id: String,
    pub(crate) terminal_id: String,
    pub(crate) generation: u64,
    pub(crate) client: AccountClient,
    pub(crate) account_id: Option<String>,
    pub(crate) session_id: String,
    pub(crate) model: String,
    pub(crate) tokens: AdapterTokens,
}

/// Which accounts' buckets a read takes (usage.md 3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccountScope<'a> {
    Any,
    Without,
    One(&'a str),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct LedgerFilter<'a> {
    pub(crate) project_id: Option<&'a str>,
    pub(crate) role_id: Option<&'a str>,
    pub(crate) client: Option<AccountClient>,
    pub(crate) account: AccountScope<'a>,
}

impl Default for LedgerFilter<'_> {
    fn default() -> Self {
        Self {
            project_id: None,
            role_id: None,
            client: None,
            account: AccountScope::Any,
        }
    }
}

/// A generation of a role tab that overlaps a period (usage.md 3.6).
#[derive(Debug, Clone)]
pub(crate) struct LaunchRow {
    pub(crate) terminal_id: String,
    pub(crate) generation: u64,
    pub(crate) client: AccountClient,
}

#[derive(Debug, Clone)]
pub(crate) struct AccountName {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) client: AccountClient,
    pub(crate) removed: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct RoleName {
    pub(crate) id: String,
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) project_id: String,
    pub(crate) removed: bool,
}

const MAX_BUCKETS: usize = 10_000;

impl Store {
    pub(crate) fn usage(
        &self,
        args: &UsageArgs,
        from: Millis,
        to: Option<Millis>,
        after_hour: Option<Millis>,
        max_frame_bytes: u64,
    ) -> Result<UsageResult, StoreError> {
        let after = args.after.as_ref();
        let mut statement = self.connection.prepare(
            "SELECT * FROM usage_buckets WHERE hour >= ?1 AND (?2 IS NULL OR hour < ?2)
             AND (?3 IS NULL OR project_id = ?3) AND (?4 IS NULL OR role_id = ?4)
             AND (?5 IS NULL OR (hour, terminal_id, generation, session_id, model) > (?5, ?6, ?7, ?8, ?9))
             ORDER BY hour, terminal_id, generation, session_id, model LIMIT ?10",
        )?;
        let mut rows = statement.query(params![
            from,
            to,
            args.project_id,
            args.role_id,
            after_hour,
            after.map(|key| key.terminal_id.as_str()),
            after
                .map(|key| sqlite_integer(key.generation))
                .transpose()?,
            after.map(|key| key.session_id.as_str()),
            after.map(|key| key.model.as_str()),
            MAX_BUCKETS as i64 + 1,
        ])?;
        let mut page = UsageResult {
            buckets: Vec::new(),
            next: None,
        };
        // Reserve the response envelope and the result's object and array delimiters.
        let mut bytes = 128;
        while let Some(row) = rows.next()? {
            let bucket = bucket(row)?;
            let bucket_bytes = serde_json::to_vec(&bucket)?.len() as u64 + 1;
            let key_bytes = serde_json::to_vec(&key(&bucket))?.len() as u64;
            if page.buckets.len() == MAX_BUCKETS
                || (!page.buckets.is_empty() && bytes + bucket_bytes + key_bytes > max_frame_bytes)
            {
                page.next = page.buckets.last().map(key);
                break;
            }
            bytes += bucket_bytes;
            page.buckets.push(bucket);
        }
        Ok(page)
    }

    /// Run reads against one snapshot of the store (usage.md 5.2).
    pub(crate) fn read_snapshot<T, E: From<StoreError>>(
        &self,
        read: impl FnOnce(&Store) -> Result<T, E>,
    ) -> Result<T, E> {
        let transaction = self
            .connection
            .unchecked_transaction()
            .map_err(StoreError::from)?;
        let value = read(self)?;
        transaction.commit().map_err(StoreError::from)?;
        Ok(value)
    }

    /// The raw connection, for tests that seed rows the writers would make.
    #[cfg(test)]
    pub(crate) fn connection(&self) -> &rusqlite::Connection {
        &self.connection
    }

    /// Install the sink that hears of each commit of usage buckets.
    pub(crate) fn set_usage_sink(&mut self, sink: UsageSink) {
        self.usage_sink = Some(sink);
    }

    pub(crate) fn notify_usage(&self, commit: UsageCommit) {
        if let Some(sink) = &self.usage_sink {
            sink(commit);
        }
    }

    /// The buckets with `from <= hour < to` under the filter, oldest first.
    pub(crate) fn ledger(
        &self,
        from: Millis,
        to: Millis,
        filter: &LedgerFilter<'_>,
    ) -> Result<Vec<LedgerRow>, StoreError> {
        let (mode, account) = match filter.account {
            AccountScope::Any => (0_i64, None),
            AccountScope::Without => (1, None),
            AccountScope::One(id) => (2, Some(id)),
        };
        let client = filter.client.map(enum_text).transpose()?;
        let mut statement = self.connection.prepare(
            "SELECT * FROM usage_buckets WHERE hour >= ?1 AND hour < ?2
             AND (?3 IS NULL OR project_id = ?3) AND (?4 IS NULL OR role_id = ?4)
             AND (?5 IS NULL OR client = ?5)
             AND (?6 = 0 OR (?6 = 1 AND account_id IS NULL) OR (?6 = 2 AND account_id = ?7))",
        )?;
        let rows = statement.query_and_then(
            params![
                from,
                to,
                filter.project_id,
                filter.role_id,
                client,
                mode,
                account
            ],
            |row| -> Result<LedgerRow, StoreError> {
                Ok(LedgerRow {
                    hour: row.get("hour")?,
                    project_id: row.get("project_id")?,
                    role_id: row.get("role_id")?,
                    terminal_id: row.get("terminal_id")?,
                    generation: unsigned(row.get("generation")?)?,
                    client: from_text(row, "client")?,
                    account_id: row.get("account_id")?,
                    session_id: row.get("session_id")?,
                    model: row.get("model")?,
                    tokens: tokens(row)?,
                })
            },
        )?;
        rows.collect()
    }

    /// The generations of role tabs started before `to` and not ended before
    /// `from`, narrowed as the buckets are (usage.md 3.6).
    pub(crate) fn launches(
        &self,
        from: Millis,
        to: Millis,
        filter: &LedgerFilter<'_>,
    ) -> Result<Vec<LaunchRow>, StoreError> {
        let (mode, account) = match filter.account {
            AccountScope::Any => (0_i64, None),
            AccountScope::Without => (1, None),
            AccountScope::One(id) => (2, Some(id)),
        };
        let client = filter.client.map(enum_text).transpose()?;
        let mut statement = self.connection.prepare(
            "SELECT g.terminal_id, g.n, json_extract(g.launch, '$.client') AS client
             FROM generations g JOIN terminals t ON t.id = g.terminal_id
             WHERE t.role_id IS NOT NULL AND g.launch IS NOT NULL
               AND g.started_at < ?2 AND (g.ended_at IS NULL OR g.ended_at >= ?1)
               AND (?3 IS NULL OR t.project_id = ?3) AND (?4 IS NULL OR t.role_id = ?4)
               AND (?5 IS NULL OR json_extract(g.launch, '$.client') = ?5)
               AND (?6 = 0 OR (?6 = 1 AND json_extract(g.launch, '$.account_id') IS NULL)
                    OR (?6 = 2 AND json_extract(g.launch, '$.account_id') = ?7))",
        )?;
        let rows = statement.query_and_then(
            params![
                from,
                to,
                filter.project_id,
                filter.role_id,
                client,
                mode,
                account
            ],
            |row| -> Result<Option<LaunchRow>, StoreError> {
                let Some(client) = row.get::<_, Option<String>>("client")? else {
                    return Ok(None);
                };
                Ok(Some(LaunchRow {
                    terminal_id: row.get("terminal_id")?,
                    generation: unsigned(row.get("n")?)?,
                    client: serde_json::from_value(serde_json::Value::String(client))?,
                }))
            },
        )?;
        rows.filter_map(Result::transpose).collect()
    }

    /// Every account, removed ones included, for the labels of rows.
    pub(crate) fn usage_account_names(&self) -> Result<Vec<AccountName>, StoreError> {
        read_many(
            &self.connection,
            "SELECT id, label, client, removed_at FROM accounts",
            [],
            |row| {
                Ok(AccountName {
                    id: row.get("id")?,
                    label: row.get("label")?,
                    client: from_text(row, "client")?,
                    removed: row.get::<_, Option<i64>>("removed_at")?.is_some(),
                })
            },
        )
    }

    /// Every role, removed ones included.
    pub(crate) fn usage_role_names(&self) -> Result<Vec<RoleName>, StoreError> {
        read_many(
            &self.connection,
            "SELECT id, key, title, project_id, removed_at FROM roles",
            [],
            |row| {
                Ok(RoleName {
                    id: row.get("id")?,
                    key: row.get("key")?,
                    title: row.get("title")?,
                    project_id: row.get("project_id")?,
                    removed: row.get::<_, Option<i64>>("removed_at")?.is_some(),
                })
            },
        )
    }

    /// Whether the store ever had an account (`"accounts"`) or a role (`"roles"`) with the id.
    pub(crate) fn usage_entity_exists(
        &self,
        table: &'static str,
        id: &str,
    ) -> Result<bool, StoreError> {
        debug_assert!(matches!(table, "accounts" | "roles"));
        Ok(self.connection.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE id = ?1)"),
            [id],
            |row| row.get(0),
        )?)
    }

    /// (project, account) pairs with a role tab running on the account now (usage.md 2.4).
    pub(crate) fn usage_bound_pairs(&self) -> Result<Vec<(String, String)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT DISTINCT t.project_id AS project_id, json_extract(g.launch, '$.account_id') AS account_id
             FROM terminals t JOIN generations g ON g.terminal_id = t.id AND g.n = t.generation
             WHERE t.role_id IS NOT NULL AND t.state IN ('starting', 'running')
               AND t.project_id IS NOT NULL AND json_extract(g.launch, '$.account_id') IS NOT NULL",
            [],
            |row| Ok((row.get("project_id")?, row.get("account_id")?)),
        )
    }

    /// (project, account) pairs where a live role has the account saved (usage.md 2.4).
    pub(crate) fn usage_saved_pairs(&self) -> Result<Vec<(String, String)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT DISTINCT r.project_id AS project_id, b.account_id AS account_id
             FROM role_accounts b JOIN roles r ON r.id = b.role_id WHERE r.removed_at IS NULL",
            [],
            |row| Ok((row.get("project_id")?, row.get("account_id")?)),
        )
    }

    /// (project, account, newest bucket hour) of the buckets at or after `from` (usage.md 2.4).
    pub(crate) fn usage_used_pairs(
        &self,
        from: Millis,
    ) -> Result<Vec<(String, String, Millis)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT project_id, account_id, max(hour) AS newest FROM usage_buckets
             WHERE account_id IS NOT NULL AND hour >= ?1 GROUP BY project_id, account_id",
            [from],
            |row| {
                Ok((
                    row.get("project_id")?,
                    row.get("account_id")?,
                    row.get("newest")?,
                ))
            },
        )
    }

    pub(crate) fn generation_usage(
        &self,
        terminal: &str,
        generation: Option<u64>,
    ) -> Result<Option<AdapterTokens>, StoreError> {
        read_one(
            &self.connection,
            "SELECT sum(input_tokens) AS input_tokens, sum(cache_read_tokens) AS cache_read_tokens,
                    sum(cache_write_tokens) AS cache_write_tokens, sum(output_tokens) AS output_tokens,
                    sum(reasoning_tokens) AS reasoning_tokens
             FROM usage_buckets WHERE terminal_id = ?1
               AND generation = coalesce(?2, (SELECT generation FROM terminals WHERE id = ?1))
             HAVING count(*) > 0",
            params![terminal, generation.map(sqlite_integer).transpose()?],
            tokens,
        )
    }
}

fn bucket(row: &Row<'_>) -> Result<UsageBucket, StoreError> {
    let known = |column| -> Result<_, StoreError> {
        let value: String = row.get(column)?;
        Ok((!value.is_empty()).then_some(value))
    };
    Ok(UsageBucket {
        project_id: row.get("project_id")?,
        role_id: row.get("role_id")?,
        terminal_id: row.get("terminal_id")?,
        generation: unsigned(row.get("generation")?)?,
        client: from_text(row, "client")?,
        account_id: row.get("account_id")?,
        session_id: known("session_id")?,
        model: known("model")?,
        hour: timestamp(row.get("hour")?),
        tokens: tokens(row)?,
        cost_usd_estimate: row.get("cost_usd_estimate")?,
        source: from_text(row, "source")?,
    })
}

fn key(bucket: &UsageBucket) -> UsageKey {
    UsageKey {
        hour: bucket.hour.clone(),
        terminal_id: bucket.terminal_id.clone(),
        generation: bucket.generation,
        session_id: bucket.session_id.clone().unwrap_or_default(),
        model: bucket.model.clone().unwrap_or_default(),
    }
}

fn tokens(row: &Row<'_>) -> Result<AdapterTokens, StoreError> {
    Ok(AdapterTokens {
        input_tokens: unsigned(row.get("input_tokens")?)?,
        cache_read_tokens: unsigned(row.get("cache_read_tokens")?)?,
        cache_write_tokens: unsigned(row.get("cache_write_tokens")?)?,
        output_tokens: unsigned(row.get("output_tokens")?)?,
        reasoning_tokens: row
            .get::<_, Option<i64>>("reasoning_tokens")?
            .map(unsigned)
            .transpose()?,
    })
}
