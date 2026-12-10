//! Usage ledger reads and generation totals (adapters §7–8).

use rusqlite::{Row, params};

use super::{
    Millis, Store, StoreError,
    entities::{from_text, read_one, sqlite_integer, unsigned},
};
use crate::{
    supervisor::timestamp,
    wire::agents::{AdapterTokens, UsageArgs, UsageBucket, UsageKey, UsageResult},
};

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
             AND (?5 IS NULL OR (hour, terminal_id, generation, session_id, model) >= (?5, ?6, ?7, ?8, ?9))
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
