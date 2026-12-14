//! Per-response usage in a verified Codex rollout (adapters.md section 7).

use serde_json::Value;

use crate::{
    claude::UsageRecord,
    wire::{accounts::parse_limit_timestamp, agents::AdapterTokens},
};

pub(crate) fn decode(
    line: &[u8],
    session_id: &str,
    launch_model: Option<&str>,
    at: i64,
) -> Result<Option<UsageRecord>, ()> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    let row: Value = serde_json::from_slice(line).map_err(|_| ())?;
    if !row.is_object() {
        return Err(());
    }
    if row["type"] != "disabled_token_usage_record" {
        return Ok(None);
    }
    let payload = &row["payload"];
    if payload["thread_id"].as_str() != Some(session_id) {
        return Err(());
    }
    let id = payload["response_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or(())?;
    let usage = &payload["usage"];
    let token_count = |value: &Value| u64::try_from(value.as_i64().ok_or(())?).map_err(|_| ());
    let required = |key| token_count(&usage[key]);
    let cached = required("cached_input_tokens")?;
    let input = required("input_tokens")?.checked_sub(cached).ok_or(())?;
    let cache_write = usage
        .get("cache_write_input_tokens")
        .map_or(Ok(0), token_count)?;
    let at = row["timestamp"]
        .as_str()
        .and_then(parse_limit_timestamp)
        .unwrap_or(at);
    Ok(Some(UsageRecord {
        id: id.into(),
        model: payload["model"]
            .as_str()
            .or(launch_model)
            .unwrap_or_default()
            .into(),
        hour: at.div_euclid(3_600_000) * 3_600_000,
        at,
        tokens: AdapterTokens {
            input_tokens: input,
            cache_read_tokens: cached,
            cache_write_tokens: cache_write,
            output_tokens: required("output_tokens")?,
            reasoning_tokens: Some(required("reasoning_output_tokens")?),
        },
    }))
}

#[cfg(test)]
#[path = "../../../tests/fixtures/codex/usage_rollout.rs"]
mod fixture;

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::fixture::{REPLACEMENT, SESSION, path, turns};
    use crate::{
        claude::{Transcript, UsageRecord},
        wire::agents::AccountClient,
    };

    fn batch(path: &Path, session: &str, start: u64, end: Option<u64>) -> Vec<UsageRecord> {
        let transcript = Transcript {
            path: path.into(),
            session_id: session.into(),
        };
        let batch = transcript
            .batch_for(AccountClient::Codex, start, end, Some("launch-alias"), 0)
            .unwrap();
        assert!(!batch.unreadable);
        batch.records
    }

    #[test]
    fn codex_usage_decodes_new_resumed_and_replaced_rollouts() {
        let dir = tempfile::tempdir().unwrap();
        let (first, resumed) = turns();
        for session in [SESSION, REPLACEMENT] {
            let file = dir.path().join(session);
            fs::write(&file, format!("{first}{resumed}").replace(SESSION, session)).unwrap();
            for (id, start, end) in [
                ("response-1", 0, Some(first.len() as u64)),
                ("response-4", first.len() as u64, None),
            ] {
                let records = batch(&file, session, start, end);
                let [record] = records.as_slice() else {
                    panic!("expected one response record, got {records:?}");
                };
                assert_eq!(record.id, id);
                assert_eq!(record.model, "gpt-5.2");
                assert_eq!(record.hour, 1_796_896_800_000);
                assert_eq!(record.tokens.input_tokens, 18);
                assert_eq!(record.tokens.cache_read_tokens, 5);
                assert_eq!(record.tokens.cache_write_tokens, 0);
                assert_eq!(record.tokens.output_tokens, 7);
                assert_eq!(record.tokens.reasoning_tokens, Some(2));
            }
        }
    }

    #[test]
    fn codex_usage_waits_for_a_complete_record_before_replay() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rollout.jsonl");
        let (first, _) = turns();
        fs::write(&file, first).unwrap();
        let start: usize = first.split_inclusive('\n').take(2).map(str::len).sum();
        let record_len = first.split_inclusive('\n').nth(2).unwrap().len();
        let end = (start + record_len) as u64;
        assert!(batch(&file, SESSION, start as u64, Some(end - 1)).is_empty());
        let complete = batch(&file, SESSION, start as u64, Some(end));
        assert_eq!(complete.len(), 1);
        assert_eq!(complete[0].id, "response-1");
    }

    #[test]
    fn codex_usage_keeps_the_response_id_when_a_rollout_is_copied() {
        let dir = tempfile::tempdir().unwrap();
        let source = path(&dir.path().join("source"), "original");
        let target = path(&dir.path().join("target"), "renamed");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&source, turns().0).unwrap();
        fs::copy(&source, &target).unwrap();
        for file in [source, target] {
            let records = batch(&file, SESSION, 0, None);
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].id, "response-1");
        }
    }
}
