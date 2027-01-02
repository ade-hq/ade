//! Usage ledger reads and generation totals (adapters §7–8).

use std::sync::Arc;

use rusqlite::{Row, ToSql, params, params_from_iter};

use super::{
    Millis, Store, StoreError,
    entities::{enum_text, from_text, read_many, read_one, sqlite_integer, unsigned},
};
use crate::{
    supervisor::timestamp,
    wire::{
        agents::{AccountClient, AdapterTokens, UsageArgs, UsageBucket, UsageKey, UsageResult},
        usage::UsageTaskKindTotal,
    },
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
    pub(crate) local_engine: Option<String>,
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
    pub(crate) kind: crate::wire::accounts::AccountKind,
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

/// The ledger read of a period. A project's read is its own statement, so that it searches
/// `usage_buckets_project_hour` (usage.md 5.9); an optional `project_id` predicate would scan.
/// Parameters: from, to, role, client, account mode, account, and the project for its read.
pub(crate) fn ledger_sql(project: bool) -> String {
    format!(
        "SELECT * FROM usage_buckets WHERE hour >= ?1 AND hour < ?2{}
         AND (?3 IS NULL OR role_id = ?3) AND (?4 IS NULL OR client = ?4)
         AND (?5 = 0 OR (?5 = 1 AND account_id IS NULL) OR (?5 = 2 AND account_id = ?6))",
        if project { " AND project_id = ?7" } else { "" }
    )
}

/// The launch read, split the same way: a project's launches are found through its terminals.
pub(crate) fn launches_sql(project: bool) -> String {
    format!(
        "SELECT g.terminal_id, g.n, json_extract(g.launch, '$.client') AS client
         FROM terminals t JOIN generations g ON g.terminal_id = t.id
         WHERE t.role_id IS NOT NULL AND g.launch IS NOT NULL{}
           AND g.started_at < ?2 AND (g.ended_at IS NULL OR g.ended_at >= ?1)
           AND (?3 IS NULL OR t.role_id = ?3)
           AND (?4 IS NULL OR json_extract(g.launch, '$.client') = ?4)
           AND (?5 = 0 OR (?5 = 1 AND json_extract(g.launch, '$.account_id') IS NULL)
                OR (?5 = 2 AND json_extract(g.launch, '$.account_id') = ?6))",
        if project {
            " AND t.project_id = ?7"
        } else {
            ""
        }
    )
}

/// Weighted tokens on an account (accounts.md 4.4): the project's own from bucket hour `from`
/// and the other projects' from `others_from`. The weights are scaled by 20: input 20, cache
/// write 25, cache read 2 and `output_weight` for output. A sum that does not fit an `i64` is a
/// store error, never a wrapped or a saturated number; both the account gates and `usage.limits`
/// add up through here.
pub(crate) fn weighted_sums<'a>(
    rows: impl IntoIterator<Item = &'a WeightRow>,
    project: &str,
    (from, others_from): (Millis, Millis),
    output_weight: i64,
) -> Result<(i64, i64), StoreError> {
    const RANGE: StoreError = StoreError::InvalidData("weighted usage is out of range");
    let (mut own, mut others) = (0_i64, 0_i64);
    for row in rows {
        let weighted = row
            .input
            .checked_mul(20)
            .and_then(|sum| sum.checked_add(row.cache_write.checked_mul(25)?))
            .and_then(|sum| sum.checked_add(row.cache_read.checked_mul(2)?))
            .and_then(|sum| sum.checked_add(row.output.checked_mul(output_weight)?))
            .ok_or(RANGE)?;
        if row.project_id == project {
            if row.hour >= from {
                own = own.checked_add(weighted).ok_or(RANGE)?;
            }
        } else if row.hour >= others_from {
            others = others.checked_add(weighted).ok_or(RANGE)?;
        }
    }
    Ok((own, others))
}

/// Token sums of one account, project and bucket hour, for the share gates.
#[derive(Debug, Clone)]
pub(crate) struct WeightRow {
    pub(crate) account_id: String,
    pub(crate) project_id: String,
    pub(crate) hour: Millis,
    pub(crate) input: i64,
    pub(crate) cache_write: i64,
    pub(crate) cache_read: i64,
    pub(crate) output: i64,
}

impl Store {
    /// The latest possible missing usage on this account as of a gate check.
    /// An unreadable generation can have missing usage anywhere in its span.
    pub(crate) fn account_usage_gap(
        &self,
        account: &str,
        at: Millis,
    ) -> Result<Option<Millis>, StoreError> {
        Ok(self.connection.query_row(
            "SELECT MAX(min(coalesce(g.ended_at, ?2), ?2))
             FROM generations g
             WHERE json_extract(g.launch, '$.account_id') = ?1 AND g.started_at <= ?2
               AND EXISTS (SELECT 1 FROM json_each(g.launch, '$.adapter.binding.notes')
                           WHERE value = 'usage_unreadable')",
            params![account, at],
            |row| row.get(0),
        )?)
    }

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
        let mut statement = self
            .connection
            .prepare(&ledger_sql(filter.project_id.is_some()))?;
        let mut bound: Vec<&dyn ToSql> =
            vec![&from, &to, &filter.role_id, &client, &mode, &account];
        if filter.project_id.is_some() {
            bound.push(&filter.project_id);
        }
        let rows = statement.query_and_then(
            params_from_iter(bound),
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
                    local_engine: row.get("local_engine")?,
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
        let mut statement = self
            .connection
            .prepare(&launches_sql(filter.project_id.is_some()))?;
        let mut bound: Vec<&dyn ToSql> =
            vec![&from, &to, &filter.role_id, &client, &mode, &account];
        if filter.project_id.is_some() {
            bound.push(&filter.project_id);
        }
        let rows = statement.query_and_then(
            params_from_iter(bound),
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

    /// The sums behind every account's share gate from bucket hour `from` on, in one scan of the
    /// ledger (accounts.md 4.4 weights them; `usage.limits` does that in memory).
    pub(crate) fn usage_weight_rows(&self, from: Millis) -> Result<Vec<WeightRow>, StoreError> {
        read_many(
            &self.connection,
            "SELECT account_id, project_id, hour, sum(input_tokens) AS input,
                    sum(cache_write_tokens) AS cache_write, sum(cache_read_tokens) AS cache_read,
                    sum(output_tokens) AS output
             FROM usage_buckets WHERE account_id IS NOT NULL AND hour >= ?1
             GROUP BY account_id, project_id, hour",
            [from],
            |row| {
                Ok(WeightRow {
                    account_id: row.get("account_id")?,
                    project_id: row.get("project_id")?,
                    hour: row.get("hour")?,
                    input: row.get("input")?,
                    cache_write: row.get("cache_write")?,
                    cache_read: row.get("cache_read")?,
                    output: row.get("output")?,
                })
            },
        )
    }

    /// Every account, removed ones included, for the labels of rows.
    pub(crate) fn usage_account_names(&self) -> Result<Vec<AccountName>, StoreError> {
        read_many(
            &self.connection,
            "SELECT id, label, client, kind, removed_at FROM accounts",
            [],
            |row| {
                Ok(AccountName {
                    id: row.get("id")?,
                    label: row.get("label")?,
                    client: from_text(row, "client")?,
                    kind: from_text(row, "kind")?,
                    removed: row.get::<_, Option<i64>>("removed_at")?.is_some(),
                })
            },
        )
    }

    /// Every role, removed ones included.
    pub(crate) fn usage_role_names(&self) -> Result<Vec<RoleName>, StoreError> {
        read_many(
            &self.connection,
            "SELECT id, key, COALESCE(legacy_title, title) AS title, project_id, removed_at FROM roles",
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
        local_engine: row.get("local_engine")?,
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

/// Called only for a newly counted record, in the ledger and cursor transaction.
pub(super) fn count_task_usage(
    tx: &rusqlite::Transaction<'_>,
    terminal: &str,
    generation: u64,
    client: &str,
    record: &crate::claude::UsageRecord,
) -> Result<(), StoreError> {
    let tokens = &record.tokens;
    tx.execute(
        "INSERT INTO task_usage
             (assignment_id, terminal_id, generation, client, model, input_tokens,
              cache_read_tokens, cache_write_tokens, output_tokens, reasoning_tokens)
         SELECT a.id, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9
         FROM terminals t JOIN roles r ON r.id = t.role_id
         JOIN task_assignments a ON a.role_id = r.id
         WHERE t.id = ?1 AND coalesce(r.seat, '') NOT IN ('pm','lead','duty')
           AND r.standing IS NULL AND a.purpose IN ('work','review') AND a.started_at <= ?10
         ORDER BY a.started_at DESC, a.id DESC LIMIT 1
         ON CONFLICT DO UPDATE SET input_tokens = input_tokens + excluded.input_tokens,
           cache_read_tokens = cache_read_tokens + excluded.cache_read_tokens,
           cache_write_tokens = cache_write_tokens + excluded.cache_write_tokens,
           output_tokens = output_tokens + excluded.output_tokens,
           client = excluded.client,
           reasoning_tokens = CASE WHEN excluded.reasoning_tokens IS NULL THEN reasoning_tokens
             ELSE coalesce(reasoning_tokens, 0) + excluded.reasoning_tokens END",
        params![
            terminal,
            sqlite_integer(generation)?,
            client,
            record.model,
            sqlite_integer(tokens.input_tokens)?,
            sqlite_integer(tokens.cache_read_tokens)?,
            sqlite_integer(tokens.cache_write_tokens)?,
            sqlite_integer(tokens.output_tokens)?,
            tokens.reasoning_tokens.map(sqlite_integer).transpose()?,
            record.at,
        ],
    )?;
    Ok(())
}

pub(crate) struct ClosedUsageTask {
    pub id: String,
    pub kind: crate::wire::tasks::TaskKind,
    pub first_approved: Option<bool>,
    pub reopened: bool,
    pub regressions: u64,
}

pub(crate) struct TaskModelEvidence {
    pub task_id: String,
    pub client: Option<AccountClient>,
    pub model: Option<String>,
    /// None for a launch; Some(0) when a record has only cache reads.
    pub counted_tokens: Option<u128>,
}

const CLOSED_USAGE_TASKS: &str = "
    SELECT id, kind, opened_at, closed_at FROM tasks
    WHERE closed_at >= ?1 AND closed_at < ?2 AND state = 'closed'
      AND json_extract(close, '$.outcome') = 'merged'
      AND (?3 IS NULL OR project_id = ?3)";

impl Store {
    pub(crate) fn task_kind_usage(
        &self,
        project: Option<&str>,
    ) -> Result<Vec<UsageTaskKindTotal>, StoreError> {
        read_many(
            &self.connection,
            "SELECT t.kind, COUNT(DISTINCT t.id) AS tasks,
                    CAST(MIN(9007199254740991, TOTAL(u.input_tokens)
                        + TOTAL(u.cache_write_tokens) + TOTAL(u.output_tokens)) AS INTEGER)
                        AS counted_tokens
             FROM tasks t
             JOIN task_assignments a ON a.task_id = t.id
             JOIN task_usage u ON u.assignment_id = a.id
             WHERE (?1 IS NULL OR t.project_id = ?1)
             GROUP BY t.kind
             ORDER BY t.kind",
            [project],
            |row| {
                Ok(UsageTaskKindTotal {
                    kind: from_text(row, "kind")?,
                    tasks: unsigned(row.get("tasks")?)?,
                    counted_tokens: unsigned(row.get("counted_tokens")?)?,
                })
            },
        )
    }

    pub(crate) fn closed_usage_tasks(
        &self,
        from: Millis,
        to: Millis,
        project: Option<&str>,
    ) -> Result<Vec<ClosedUsageTask>, StoreError> {
        read_many(
            &self.connection,
            &format!(
                "WITH sample AS ({CLOSED_USAGE_TASKS})
                 SELECT t.id, t.kind,
                   (SELECT verdict = 'approve' FROM review_receipts
                    WHERE task_id = t.id AND at >= t.opened_at AND at <= t.closed_at
                    ORDER BY round LIMIT 1) AS first_approved,
                   EXISTS(SELECT 1 FROM task_events WHERE task_id = t.id AND kind = 'reopened') AS reopened,
                   (SELECT count(*) FROM task_events WHERE task_id = t.id AND kind = 'regression') AS regressions
                 FROM sample t"
            ),
            params![from, to, project],
            |row| {
                Ok(ClosedUsageTask {
                    id: row.get("id")?,
                    kind: from_text(row, "kind")?,
                    first_approved: row.get("first_approved")?,
                    reopened: row.get("reopened")?,
                    regressions: unsigned(row.get("regressions")?)?,
                })
            },
        )
    }

    pub(crate) fn task_model_evidence(
        &self,
        from: Millis,
        to: Millis,
        project: Option<&str>,
    ) -> Result<Vec<TaskModelEvidence>, StoreError> {
        read_many(
            &self.connection,
            &format!(
                "WITH sample AS ({CLOSED_USAGE_TASKS}),
                 work AS (
                   SELECT a.id, a.task_id FROM sample t JOIN task_assignments a ON a.task_id = t.id
                   WHERE a.purpose = 'work'
                 )
                 SELECT w.task_id, coalesce(u.client, g.client) AS client, u.model,
                        u.input_tokens, u.cache_write_tokens, u.output_tokens
                 FROM work w JOIN task_usage u ON u.assignment_id = w.id
                 LEFT JOIN assignment_generations g ON g.assignment_id = w.id
                   AND g.terminal_id = u.terminal_id AND g.generation = u.generation
                 UNION ALL
                 SELECT w.task_id, g.client, g.model, NULL, NULL, NULL
                 FROM work w JOIN assignment_generations g ON g.assignment_id = w.id
                 WHERE NOT EXISTS (
                   SELECT 1 FROM task_usage u WHERE u.assignment_id = g.assignment_id
                     AND u.terminal_id = g.terminal_id AND u.generation = g.generation
                 )"
            ),
            params![from, to, project],
            |row| {
                let input: Option<i64> = row.get("input_tokens")?;
                let counted_tokens = input
                    .map(|input| -> Result<_, StoreError> {
                        Ok(u128::from(unsigned(input)?)
                            + u128::from(unsigned(row.get("cache_write_tokens")?)?)
                            + u128::from(unsigned(row.get("output_tokens")?)?))
                    })
                    .transpose()?;
                Ok(TaskModelEvidence {
                    task_id: row.get("task_id")?,
                    client: super::entities::optional_text(row, "client")?,
                    model: row.get("model")?,
                    counted_tokens,
                })
            },
        )
    }
}
