use ade_platform::{CanonicalPath, FileId};
use rusqlite::{Connection, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::{
    Change, Millis, Store, StoreError,
    account_plan::{self, AccountPlanMode, AccountPlanSource, EffectiveAccountPlan},
    entities::{
        apply_changes, enum_text, from_json, from_text, optional_json, optional_text, read_many,
        read_one, to_json, unsigned,
    },
};
use crate::{
    accounts::{
        ProfileRoleChoice,
        extra_usage::{Evidence, Observation, ProgramAnswer, chatgpt_sign_in, same_codex_payer},
    },
    supervisor::timestamp,
    usage::forecast,
    wire::{
        account_keys::AccountKey,
        accounts::{
            Account, AccountBinding, AccountClient, AccountHome, AccountLimitReading,
            AccountOverage, AccountProjectSettings, AccountSignIn, HomeState, LimitSource,
            LimitVerdict, OwnSkillsAgent, parse_limit_timestamp,
        },
        agents::{AdapterLimit, AdapterLimitKind},
        usage::UsageNoneWhy,
    },
};

pub use crate::accounts::extra_usage::Answers;

#[derive(Debug, Clone)]
pub struct AccountRecord {
    pub account: Account,
    pub charges: Answers,
    pub limit_failure: Option<(UsageNoneWhy, Millis)>,
    pub canonical: CanonicalPath,
    pub file_id: FileId,
    pub sole_writer_confirmed_at: Option<Millis>,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub removed_at: Option<Millis>,
    pub profile_retired: bool,
}

impl AccountRecord {
    pub(crate) fn extra_charge_recovery_wait(
        &self,
    ) -> Option<&crate::accounts::extra_usage::RecoveryWait> {
        self.charges
            .evidence
            .recovery_wait
            .as_ref()
            .filter(|wait| wait.home == self.canonical && wait.file_id.same_object(&self.file_id))
    }

    pub(crate) fn set_person_overage(&mut self, overage: AccountOverage) {
        self.charges.set_person(&mut self.account, overage);
        self.account.overage = overage;
    }

    pub(crate) fn touch(&mut self, at: Millis) {
        self.updated_at = self.updated_at.max(at);
        self.account.updated_at = timestamp(self.updated_at);
    }

    /// The time of the newest reading or edit: what a wait on the account goes by (recovery.md).
    pub(crate) fn changed_at(&self) -> Millis {
        let reading = self.account.limits.as_ref();
        let read = reading.and_then(|reading| parse_limit_timestamp(&reading.read_at));
        self.updated_at.max(read.unwrap_or(self.updated_at))
    }
}

const ACCOUNTS: &str = "SELECT a.*, json_remove(r.reading, '$.history') AS reading, r.read_at,
                        s.revision AS spending_revision, s.enabled AS spending_on,
                        s.restored AS spending_restored, s.replaced AS spending_replaced,
                        s.limit_minor AS spending_limit,
                        s.period AS spending_period, s.task_limit_minor AS spending_task_limit
                        FROM accounts a LEFT JOIN account_readings r ON a.id = r.account_id
                        LEFT JOIN account_spending s ON a.id = s.account_id";

// A failure is stored in the existing reading slot, beside the last good reading. Without one it
// is an empty, unknown read, which is kept out of Account.limits.
#[derive(Serialize, Deserialize)]
struct StoredLimits {
    #[serde(flatten)]
    reading: AccountLimitReading,
    /// Start of the question that produced these numbers. Older rows have no such evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked_at: Option<Millis>,
    /// Start of a later question that failed and left these numbers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed_asked_at: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure: Option<UsageNoneWhy>,
    /// The build of adehq that stored the failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    build: Option<String>,
    /// This sign-in has given a number. It stays when a later failure takes the reading away, and
    /// goes with the record when the sign-in changes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    numbered: bool,
    #[serde(default, skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    history: Vec<AccountLimitReading>,
}

/// Whether the reading says of a window how full it is. The service names windows of a new
/// subscription without a number.
fn has_number(reading: &AccountLimitReading) -> bool {
    (reading.windows.iter()).any(|window| window.reached || window.used_percent.is_some())
}

impl StoredLimits {
    /// A plan that one build does not know can be known to the next, which asks again.
    fn reason(&self) -> Option<UsageNoneWhy> {
        self.failure.filter(|why| {
            *why != UsageNoneWhy::ClaudePlanUnsupported
                || self.build.as_deref() == Some(ade_platform::build_id())
        })
    }
}

fn limit_history(
    connection: &Connection,
    id: &str,
) -> Result<Vec<AccountLimitReading>, StoreError> {
    Ok(read_one(
        connection,
        "SELECT json_extract(reading, '$.history') AS history FROM account_readings WHERE account_id = ?1",
        [id],
        |row| optional_json(row, "history"),
    )?
    .flatten()
    .unwrap_or_default())
}

fn gave_numbers(connection: &Connection, id: &str) -> Result<bool, StoreError> {
    let stored = read_one(
        connection,
        "SELECT json_remove(reading, '$.history') AS reading FROM account_readings
         WHERE account_id = ?1",
        [id],
        |row| from_json::<StoredLimits>(row, "reading"),
    )?;
    let Some(stored) = stored else {
        return Ok(false);
    };
    Ok(stored.numbered
        || has_number(&stored.reading)
        || limit_history(connection, id)?.iter().any(has_number))
}

impl Store {
    pub(crate) fn account_limit_history(
        &self,
        id: &str,
    ) -> Result<Vec<AccountLimitReading>, StoreError> {
        limit_history(&self.connection, id)
    }

    /// Whether a number of the account's limits was ever read for the sign-in it has now, at any
    /// age (accounts.md 3.4). A record of an older build has no mark: its numbers and its history
    /// say it.
    pub(crate) fn has_given_numbers(&self, id: &str) -> Result<bool, StoreError> {
        gave_numbers(&self.connection, id)
    }

    pub(crate) fn accounts(&self) -> Result<Vec<AccountRecord>, StoreError> {
        self.accounts_where("a.removed_at IS NULL AND a.profile_retired = 0")
    }

    pub(crate) fn registered_accounts(&self) -> Result<Vec<AccountRecord>, StoreError> {
        self.accounts_where("a.removed_at IS NULL")
    }

    pub(crate) fn history_accounts(&self) -> Result<Vec<AccountRecord>, StoreError> {
        self.accounts_where("TRUE")
    }

    fn accounts_where(&self, condition: &str) -> Result<Vec<AccountRecord>, StoreError> {
        read_many(
            &self.connection,
            &format!("{ACCOUNTS} WHERE {condition} ORDER BY a.created_at, a.id"),
            [],
            |row| account(row, self.account_reading_fresh_ms),
        )
    }

    pub(crate) fn account(&self, id: &str) -> Result<Option<AccountRecord>, StoreError> {
        read_one(
            &self.connection,
            &format!("{ACCOUNTS} WHERE a.id = ?1 AND a.removed_at IS NULL"),
            [id],
            |row| account(row, self.account_reading_fresh_ms),
        )
    }

    /// Claim the owner notice once for this committed key-store entry.
    pub(crate) fn claim_key_sign_in_notice(
        &self,
        account: &str,
        slot: uuid::Uuid,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.execute(
            "UPDATE accounts SET key_binding = json_set(key_binding, '$.refusal_notified', json('true'))
             WHERE id = ?1 AND removed_at IS NULL
               AND json_extract(key_binding, '$.slot') = ?2
               AND json_extract(key_binding, '$.refusal_notified') IS NOT 1",
            params![account, slot.to_string()],
        )? == 1)
    }

    pub(crate) fn claude_usage_probe_blocked(
        &self,
        id: &str,
        cli_version: &str,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM claude_usage_probe_blocks
                            WHERE account_id = ?1 AND cli_version = ?2)",
            params![id, cli_version],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn block_claude_usage_probe(
        &mut self,
        id: &str,
        cli_version: &str,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO claude_usage_probe_blocks (account_id, cli_version) VALUES (?1, ?2)
             ON CONFLICT (account_id, cli_version) DO NOTHING",
            params![id, cli_version],
        )?;
        Ok(())
    }

    pub(crate) fn has_claude_usage_probe_block(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM claude_usage_probe_blocks WHERE account_id = ?1)",
            [id],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn save_account_limits(
        &mut self,
        row: &mut AccountRecord,
        reading: Option<AccountLimitReading>,
        at: Millis,
    ) -> Result<bool, StoreError> {
        self.save_limit_state(row, reading, None, None, at, None)
    }

    /// A probe can finish after a session has started or brought its own numbers.
    pub(crate) fn save_charge_observation(
        &self,
        row: &mut AccountRecord,
        observation: Observation,
        at: Millis,
    ) -> Result<bool, StoreError> {
        if row.profile_retired
            || row
                .charges
                .evidence
                .program
                .is_some_and(|known| known.at >= observation.at)
            || !self.account_can_observe(&row.account.id)?
        {
            return Ok(false);
        }
        let mut evidence = row.charges.evidence.clone();
        evidence.program = Some(observation);
        let contradicted =
            row.charges.contradicted || observation.answer == ProgramAnswer::Possible;
        write_charge_evidence(
            &self.connection,
            &row.account.id,
            at,
            contradicted,
            &evidence,
        )?;
        row.touch(at);
        row.charges.evidence = evidence;
        row.charges.contradicted = contradicted;
        row.charges
            .reconcile(&mut row.account, at, self.account_reading_fresh_ms);
        Ok(true)
    }

    /// The client gave no numbers. The last ones stay with their own time, also where it cannot be
    /// asked, unless the reason is one that the page has to say instead of them. A plan that is not
    /// answered for takes away only what the question gave: what a session told stays.
    pub(crate) fn save_claude_limit_failure(
        &mut self,
        row: &mut AccountRecord,
        failure: UsageNoneWhy,
        at: Millis,
    ) -> Result<bool, StoreError> {
        self.save_claude_failure_and_charges(row, failure, at, None)
    }

    pub(crate) fn save_claude_failure_and_charges(
        &mut self,
        row: &mut AccountRecord,
        failure: UsageNoneWhy,
        at: Millis,
        evidence: Option<Observation>,
    ) -> Result<bool, StoreError> {
        let passes = matches!(
            failure,
            UsageNoneWhy::ClaudeNoAnswer
                | UsageNoneWhy::ClaudeProbeFailed
                | UsageNoneWhy::ClaudeOutputUnrecognised
                | UsageNoneWhy::ProbeNotEligible
                | UsageNoneWhy::ClaudePlatformUnsupported
        );
        let plan = failure == UsageNoneWhy::ClaudePlanUnsupported;
        let reading =
            row.account.limits.clone().filter(|reading| {
                passes || plan && reading.source == LimitSource::ClaudeStatusline
            });
        self.save_limit_state(row, reading, Some(failure), None, at, Some(evidence))
    }

    /// `failure` beside a reading: the client gave these numbers, but nothing newer.
    pub(crate) fn save_claude_limits(
        &mut self,
        row: &mut AccountRecord,
        reading: Option<AccountLimitReading>,
        failure: Option<UsageNoneWhy>,
        at: Millis,
    ) -> Result<bool, StoreError> {
        self.save_limit_state(row, reading, failure, None, at, None)
    }

    pub(crate) fn save_limit_answer(
        &mut self,
        row: &mut AccountRecord,
        reading: AccountLimitReading,
        failure: Option<UsageNoneWhy>,
        asked_at: Millis,
        at: Millis,
    ) -> Result<bool, StoreError> {
        self.save_limit_state(row, Some(reading), failure, Some(asked_at), at, None)
    }

    pub(crate) fn save_limit_answer_and_charges(
        &mut self,
        row: &mut AccountRecord,
        reading: AccountLimitReading,
        failure: Option<UsageNoneWhy>,
        (asked_at, at): (Millis, Millis),
        observation: Option<Observation>,
    ) -> Result<bool, StoreError> {
        self.save_limit_state(
            row,
            Some(reading),
            failure,
            Some(asked_at),
            at,
            Some(observation),
        )
    }

    pub(crate) fn limits_asked_at(&self, id: &str) -> Result<Option<Millis>, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT json_extract(reading, '$.asked_at') FROM account_readings WHERE account_id = ?1",
            [id],
            |row| Ok(row.get(0)?),
        )?
        .flatten())
    }

    /// Start of the last question, also of one that failed and left the numbers of an earlier one.
    pub(crate) fn limits_last_question(&self, id: &str) -> Result<Option<Millis>, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT COALESCE(json_extract(reading, '$.failed_asked_at'),
                             json_extract(reading, '$.asked_at'))
             FROM account_readings WHERE account_id = ?1",
            [id],
            |row| Ok(row.get(0)?),
        )?
        .flatten())
    }

    /// Change the recovery schedule without publishing an account edit or touching its evidence.
    pub(crate) fn save_extra_charge_recovery_wait(
        &self,
        row: &AccountRecord,
        wait: Option<crate::accounts::extra_usage::RecoveryWait>,
    ) -> Result<(), StoreError> {
        let wait = wait.as_ref().map(to_json).transpose()?;
        self.connection.execute(
            "UPDATE accounts SET extra_charge_evidence = CASE
              WHEN ?2 IS NULL THEN json_remove(extra_charge_evidence, '$.recovery_wait')
              ELSE json_set(COALESCE(extra_charge_evidence, '{}'), '$.recovery_wait', json(?2))
            END WHERE id = ?1",
            params![row.account.id, wait],
        )?;
        Ok(())
    }

    /// A status line or quota error is an observation by the session. A reply to a question
    /// can only prove what was true when asked, and a cached sample can be older still.
    pub(crate) fn limit_evidence_at(
        &self,
        id: &str,
        reading: &AccountLimitReading,
    ) -> Result<Option<Millis>, StoreError> {
        Ok(limit_evidence_time(reading, self.limits_asked_at(id)?))
    }

    /// When the core last stored what a reading gave, which is later than the reading's own time.
    pub(crate) fn limits_stored_at(&self, id: &str) -> Result<Option<Millis>, StoreError> {
        read_one(
            &self.connection,
            "SELECT read_at FROM account_readings WHERE account_id = ?1",
            [id],
            |row| Ok(row.get("read_at")?),
        )
    }

    /// Whether an agent on the account came to its usage limit and that limit still stands. The reset
    /// that was told decides, however long ago the agent ended: a window can be a month. An ended
    /// agent without one counts for a week.
    pub(crate) fn limit_told_by_an_agent(&self, id: &str, at: Millis) -> Result<bool, StoreError> {
        const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
        let stands = read_many(
            &self.connection,
            "SELECT g.ended_at, m.resets_at,
                    json_extract(g.launch, '$.adapter.binding.limit') AS told,
                    json_extract(g.launch, '$.adapter.binding.state') AS state,
                    json_extract(g.launch, '$.adapter.ended_in') AS ended_in
             FROM generations g
             LEFT JOIN recovery_marks m ON m.terminal_id = g.terminal_id AND m.generation = g.n
                 AND m.at_limit = 1
             WHERE json_extract(g.launch, '$.account_id') = ?1
               AND (g.ended_at IS NULL OR g.ended_at > ?2 OR m.resets_at > ?3)",
            params![id, at.saturating_sub(WEEK_MS), at],
            |row| {
                let ended: Option<Millis> = row.get("ended_at")?;
                let reset = if ended.is_some() {
                    if row.get::<_, Option<String>>("ended_in")?.as_deref() != Some("at_limit") {
                        return Ok(false);
                    }
                    row.get("resets_at")?
                } else {
                    let told: Option<AdapterLimit> = optional_json(row, "told")?;
                    let stands =
                        row.get::<_, Option<String>>("state")?.as_deref() == Some("at_limit");
                    let usage =
                        (told.as_ref()).is_some_and(|one| one.kind == AdapterLimitKind::UsageLimit);
                    if !stands && !usage {
                        return Ok(false);
                    }
                    told.and_then(|told| told.resets_at.as_deref().and_then(parse_limit_timestamp))
                };
                Ok(reset.is_none_or(|reset| reset > at))
            },
        )?;
        Ok(stands.contains(&true))
    }

    pub(crate) fn account_paces(&self) -> crate::pick::pace::Marks {
        self.profile_paths
            .as_ref()
            .map_or_else(Default::default, |paths| {
                crate::pick::pace::Marks::read(&paths.dirs().config)
            })
    }

    pub(crate) fn discard_account_pace(&self, id: &str) {
        if let Some(paths) = &self.profile_paths {
            let _ = self.account_paces().remove(paths.as_ref(), id);
        }
    }

    fn clear_ended_account_pace(&self, row: &AccountRecord, at: Millis) {
        if let Some(paths) = &self.profile_paths {
            let mut marks = self.account_paces();
            if marks.invalidated(row, at) {
                let _ = marks.remove(paths.as_ref(), &row.account.id);
            }
        }
    }

    fn save_limit_state(
        &mut self,
        row: &mut AccountRecord,
        reading: Option<AccountLimitReading>,
        failure: Option<UsageNoneWhy>,
        asked_at: Option<Millis>,
        at: Millis,
        program: Option<Option<Observation>>,
    ) -> Result<bool, StoreError> {
        if row.profile_retired || !self.account_can_observe(&row.account.id)? {
            return Ok(false);
        }
        // A reply cannot replace quota evidence newer than the question that produced it.
        // A used-up window that still holds gives way only to a question that began after it was
        // seen: of two that overlap, the stricter stays.
        // Charge evidence has its own ordering and can still be saved independently.
        let evidence_at = asked_at.map(|asked| {
            reading
                .as_ref()
                .and_then(|reading| parse_limit_timestamp(&reading.read_at))
                .map_or(asked, |sample| sample.min(asked))
        });
        let late = match (evidence_at, row.account.limits.as_ref()) {
            (Some(incoming), Some(stored)) => {
                let used_up = |reading: &AccountLimitReading| reading.used_up_at(at);
                let full = reading.as_ref().filter(|reading| used_up(reading));
                let overlaps = used_up(stored)
                    && full.is_none()
                    && parse_limit_timestamp(&stored.read_at)
                        .is_some_and(|seen| seen >= incoming && seen <= at);
                // The same in the other order of arrival: a used-up window is late after an answer
                // without one only if it was seen before the question of that answer began. Of two
                // used-up ones, the question that began later decides.
                let incoming = full
                    .filter(|_| !used_up(stored))
                    .and_then(|full| parse_limit_timestamp(&full.read_at))
                    .unwrap_or(incoming);
                overlaps
                    || self
                        .limit_evidence_at(&row.account.id, stored)?
                        .is_some_and(|current| current > incoming && current <= at)
            }
            _ => false,
        };
        if late {
            return match program.flatten() {
                Some(observation) => self.save_charge_observation(row, observation, at),
                None => Ok(false),
            };
        }
        self.clear_ended_account_pace(row, at);
        let observation = match program {
            Some(Some(answer)) => Some(answer),
            Some(None) => row
                .charges
                .evidence
                .program
                .map(Observation::without_confirmation),
            None => row.charges.evidence.program,
        };
        let contradicted = row.charges.contradicted
            || observation.is_some_and(|one| one.answer == ProgramAnswer::Possible);
        let changed = row.account.limits != reading
            || row.limit_failure.map(|(why, _)| why) != failure
            || row.charges.evidence.program != observation;
        if !changed && failure.is_none() {
            return Ok(false);
        }
        // Saving a failure beside the same numbers does not give them a new question.
        let failed_asked_at = asked_at.filter(|_| failure.is_some());
        let asked_at = if (asked_at.is_none() || failure.is_some())
            && reading.is_some()
            && row.account.limits == reading
        {
            self.limits_asked_at(&row.account.id)?
        } else {
            asked_at
        };
        let stored = reading.clone().or_else(|| {
            failure.map(|_| AccountLimitReading {
                codex_credits: None,
                codex_reset_grants: None,
                incomplete: false,
                source: LimitSource::ClaudeUsageCommand,
                read_at: timestamp(at),
                verdict: LimitVerdict::Unknown,
                windows: Vec::new(),
            })
        });
        // The history is read before the write, so the write lock is taken here: SQLite does not
        // wait for it once a transaction has read.
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = &row.account.id;
        if let Some(reading) = stored {
            let numbered = has_number(&reading) || gave_numbers(&tx, id)?;
            let mut history = limit_history(&tx, id)?;
            forecast::sample(&mut history, row.account.limits.as_ref(), &reading);
            let build = failure.map(|_| ade_platform::build_id().to_owned());
            let stored = StoredLimits {
                reading,
                asked_at,
                failed_asked_at,
                failure,
                build,
                numbered,
                history,
            };
            tx.execute(
                "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (account_id) DO UPDATE SET reading = excluded.reading, read_at = excluded.read_at",
                params![id, to_json(&stored)?, at],
            )?;
        } else {
            tx.execute("DELETE FROM account_readings WHERE account_id = ?1", [id])?;
        }
        if let Some(reading) = &reading {
            super::limit_policy::clear_relieved_account_stops(
                &tx,
                id,
                reading,
                limit_evidence_time(reading, asked_at),
                (at, self.account_reading_fresh_ms),
            )?;
        }
        let mut evidence = row.charges.evidence.clone();
        evidence.program = observation;
        if changed {
            write_charge_evidence(&tx, id, at, contradicted, &evidence)?;
        }
        tx.commit()?;
        if changed {
            row.touch(at);
        }
        row.account.limits = reading;
        row.limit_failure = failure.map(|why| (why, at));
        self.clear_ended_account_pace(row, at);
        row.charges.evidence = evidence;
        row.charges.contradicted = contradicted;
        row.charges
            .reconcile(&mut row.account, at, self.account_reading_fresh_ms);
        Ok(changed)
    }

    pub(crate) fn save_account_sign_in(
        &mut self,
        row: &mut AccountRecord,
        sign_in: AccountSignIn,
        at: Millis,
    ) -> Result<bool, StoreError> {
        if row.profile_retired
            || row.account.sign_in == sign_in
                && !(row.charges.codex_scope_broken() && chatgpt_sign_in(&sign_in))
            || !self.account_can_observe(&row.account.id)?
        {
            return Ok(false);
        }
        let was_broken = row.charges.codex_scope_broken();
        let changed_payer = row.account.client == AccountClient::Codex
            && !same_codex_payer(&row.account.sign_in, &sign_in);
        row.charges.observe_sign_in(
            &row.account,
            &sign_in,
            sign_in.state == crate::wire::accounts::SignInState::Unknown,
            false,
        );
        row.charges
            .reconcile(&mut row.account, at, self.account_reading_fresh_ms);
        let rebound = sign_in_rebound(&row.account.sign_in, &sign_in);
        row.account.sign_in = sign_in;
        row.touch(at);
        if row.account.client == AccountClient::Codex {
            let healed = was_broken && !row.charges.codex_scope_broken();
            self.write_codex_payer(row, changed_payer || healed, rebound)?;
        } else if rebound {
            let tx = self
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            put(&tx, row)?;
            super::limit_policy::clear_account_stops(&tx, &row.account.id)?;
            tx.commit()?;
        } else {
            put(&self.connection, row)?;
        }
        if rebound || crate::pick::pace::signed_out(row, at) {
            self.discard_account_pace(&row.account.id);
        }
        Ok(true)
    }

    pub(crate) fn codex_payer_revision(&self, id: &str) -> u64 {
        self.codex_payers.get(id).map_or(0, |payer| payer.revision)
    }

    pub(crate) fn discarded_codex_quota_asked_at(&self, id: &str) -> Option<Millis> {
        self.codex_payers.get(id)?.discarded_quota_asked_at
    }

    pub(crate) fn note_discarded_codex_quota(&mut self, id: &str, asked_at: Millis) {
        self.codex_payers
            .entry(id.into())
            .or_default()
            .discarded_quota_asked_at = Some(asked_at);
    }

    pub(crate) fn codex_quota_scope(&self, row: &AccountRecord) -> Option<u64> {
        (!row.profile_retired && !row.charges.codex_scope_broken())
            .then(|| self.codex_payer_revision(&row.account.id))
    }

    pub(crate) fn codex_quota_scope_matches(
        &self,
        row: &AccountRecord,
        asked_in: Option<u64>,
    ) -> bool {
        asked_in.is_some() && self.codex_quota_scope(row) == asked_in
    }

    pub(crate) fn save_live_codex_payer(
        &mut self,
        row: &mut AccountRecord,
        sign_in: AccountSignIn,
        at: Millis,
    ) -> Result<(), StoreError> {
        let breaks = !chatgpt_sign_in(&sign_in);
        let clear = breaks
            || row.charges.codex_scope_broken()
            || !same_codex_payer(&row.account.sign_in, &sign_in);
        let rebound = sign_in_rebound(&row.account.sign_in, &sign_in);
        if breaks {
            row.charges.break_codex_scope(&row.account);
        }
        row.charges
            .observe_sign_in(&row.account, &sign_in, false, false);
        row.account.sign_in = sign_in;
        row.charges
            .reconcile(&mut row.account, at, self.account_reading_fresh_ms);
        row.touch(at);
        self.write_codex_payer(row, clear, rebound)?;
        if rebound || crate::pick::pace::signed_out(row, at) {
            self.discard_account_pace(&row.account.id);
        }
        Ok(())
    }

    pub(crate) fn retire_codex_charge_scope(
        &mut self,
        row: &mut AccountRecord,
        at: Millis,
    ) -> Result<bool, StoreError> {
        let mut charges = row.charges.clone();
        charges.break_codex_scope(&row.account);
        if charges == row.charges && !has_account_reading(&self.connection, &row.account.id)? {
            return Ok(false);
        }
        row.charges = charges;
        row.charges
            .reconcile(&mut row.account, at, self.account_reading_fresh_ms);
        row.touch(at);
        self.write_codex_payer(row, true, false)?;
        Ok(true)
    }

    pub(crate) fn save_codex_payer(
        &mut self,
        row: &mut AccountRecord,
        clear: bool,
    ) -> Result<(), StoreError> {
        self.write_codex_payer(row, clear, false)
    }

    /// Commit the payer transition and its quota invalidation under the same store lock.
    fn write_codex_payer(
        &mut self,
        row: &mut AccountRecord,
        clear: bool,
        rebound: bool,
    ) -> Result<(), StoreError> {
        let id = &row.account.id;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let live: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM accounts WHERE id = ?1 AND removed_at IS NULL AND profile_retired = 0)",
            [id],
            |row| row.get(0),
        )?;
        if !live || row.profile_retired || row.removed_at.is_some() {
            return Err(StoreError::InvalidData("Codex account is no longer live"));
        }
        if clear {
            tx.execute("DELETE FROM account_readings WHERE account_id = ?1", [id])?;
            if has_account_reading(&tx, id)? {
                return Err(StoreError::InvalidData(
                    "Codex account reading was not cleared",
                ));
            }
        }
        if put_account(&tx, row)? != 1 {
            return Err(StoreError::InvalidData("Codex payer was not saved"));
        }
        if rebound {
            super::limit_policy::clear_account_stops(&tx, id)?;
        }
        tx.commit()?;
        if clear {
            let payer = self.codex_payers.entry(id.clone()).or_default();
            payer.revision += 1;
            if !row.charges.codex_scope_broken() {
                payer.discarded_quota_asked_at = None;
            }
            row.account.limits = None;
            row.limit_failure = None;
            self.clear_ended_account_pace(row, row.updated_at);
        }
        Ok(())
    }

    fn account_can_observe(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM accounts WHERE id = ?1 AND removed_at IS NULL AND profile_retired = 0)",
            [id],
            |row| row.get(0),
        )?)
    }

    /// The latest vendor stop on this Claude account since the full sample. A stop recorded by
    /// an older build has no separate gate time, so its generation's end is the available bound.
    pub(crate) fn claude_vendor_stop_since(
        &self,
        id: &str,
        sample_at: Millis,
    ) -> Result<Option<Millis>, StoreError> {
        let stops = read_many(
            &self.connection,
            "SELECT g.ended_at,
                    json_extract(g.launch, '$.adapter.binding.gate_stop.gate') AS gate,
                    json_extract(g.launch, '$.adapter.vendor_gate_stopped_at') AS gate_at,
                    json_extract(g.launch, '$.adapter.binding.limit.kind') AS limit_kind,
                    json_extract(g.launch, '$.adapter.binding.state_since') AS state_since
             FROM generations g
             WHERE json_extract(g.launch, '$.account_id') = ?1
               AND (g.ended_at IS NULL OR g.ended_at >= ?2)",
            params![id, sample_at],
            |row| {
                let ended: Option<Millis> = row.get("ended_at")?;
                let saved: Option<Millis> = row.get("gate_at")?;
                let gate = saved.or(
                    if row.get::<_, Option<String>>("gate")?.as_deref() == Some("vendor_limit") {
                        ended
                    } else {
                        None
                    },
                );
                let native = if row.get::<_, Option<String>>("limit_kind")?.as_deref()
                    == Some("usage_limit")
                {
                    row.get::<_, Option<String>>("state_since")?
                        .as_deref()
                        .and_then(parse_limit_timestamp)
                } else {
                    None
                };
                Ok(gate.max(native))
            },
        )?;
        Ok(stops
            .into_iter()
            .flatten()
            .filter(|at| *at >= sample_at)
            .max())
    }

    pub(crate) fn removed_account(
        &self,
        client: AccountClient,
        home: &CanonicalPath,
        file_id: &FileId,
    ) -> Result<Option<AccountRecord>, StoreError> {
        read_one(
            &self.connection,
            &format!(
                "{ACCOUNTS} WHERE a.client = ?1 AND a.home_canonical = ?2
                     AND a.home_file_id = ?3 AND a.removed_at IS NOT NULL AND a.profile_retired = 0
                     AND NOT EXISTS (SELECT 1 FROM accounts retired WHERE retired.profile_retired = 1
                       AND (retired.home_canonical = a.home_canonical OR retired.home_file_id = a.home_file_id))
                     ORDER BY a.removed_at DESC, a.id DESC LIMIT 1"
            ),
            params![enum_text(client)?, home.as_str(), file_id.as_str()],
            |row| account(row, self.account_reading_fresh_ms),
        )
    }

    pub(crate) fn account_count(&self, client: AccountClient) -> Result<i64, StoreError> {
        Ok(self.connection.query_row(
            "SELECT count(*) FROM accounts WHERE client = ?1",
            [enum_text(client)?],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn retired_profile_identity(&self, file_id: &FileId) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM accounts WHERE profile_retired = 1 AND home_file_id = ?1)",
            [file_id.as_str()],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn role_account(
        &self,
        role: &str,
        client: AccountClient,
    ) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT b.account_id FROM role_accounts b JOIN roles r ON r.id = b.role_id
             WHERE b.role_id = ?1 AND b.client = ?2 AND r.removed_at IS NULL",
            params![role, enum_text(client)?],
            |row| Ok(row.get(0)?),
        )
    }

    /// The account the person chose for the role, on whatever client (accounts.md 3.4).
    pub(crate) fn role_choice(
        &self,
        role: &str,
    ) -> Result<Option<(AccountClient, String)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT b.client, b.account_id FROM role_accounts b JOIN roles r ON r.id = b.role_id
             WHERE b.role_id = ?1 AND b.chosen_by = 'person' AND r.removed_at IS NULL",
            [role],
            |row| Ok((from_text(row, "client")?, row.get("account_id")?)),
        )
    }

    pub(crate) fn profile_role_choices(
        &self,
        client: AccountClient,
    ) -> Result<Vec<ProfileRoleChoice>, StoreError> {
        read_many(
            &self.connection,
            "SELECT r.id, COALESCE(r.legacy_title, r.title), r.project_id, r.client, b.account_id, i.account_id,
                    i.session_id, json_extract(g.launch, '$.account_id')
             FROM roles r JOIN projects p ON p.id = r.project_id
             LEFT JOIN role_accounts b ON b.role_id = r.id AND b.client = ?1
             LEFT JOIN account_import_roles i ON i.role_id = r.id AND i.client = ?1
             LEFT JOIN terminals t ON t.role_id = r.id
             LEFT JOIN generations g ON g.terminal_id = t.id AND g.n = t.generation
                AND json_extract(g.launch, '$.client') = ?1
             WHERE r.removed_at IS NULL AND p.removed_at IS NULL
             ORDER BY r.id",
            [enum_text(client)?],
            |row| {
                Ok(ProfileRoleChoice {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    project_id: row.get(2)?,
                    client: from_text(row, "client")?,
                    preference: row.get(4)?,
                    imported: row.get(5)?,
                    imported_session: row.get(6)?,
                    generation_account: row.get(7)?,
                })
            },
        )
    }

    pub(crate) fn live_role_project(&self, role: &str) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT project_id FROM roles WHERE id = ?1 AND removed_at IS NULL",
            [role],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn terminal_accounts(
        &self,
        terminal: &str,
    ) -> Result<Vec<AccountBinding>, StoreError> {
        read_many(
            &self.connection,
            "SELECT client, account_id, resolved_by FROM terminal_accounts
             WHERE terminal_id = ?1 ORDER BY client",
            [terminal],
            |row| {
                Ok(AccountBinding {
                    client: from_text(row, "client")?,
                    account_id: row.get("account_id")?,
                    resolved_by: from_text(row, "resolved_by")?,
                })
            },
        )
    }

    pub(crate) fn preferred_project_account(
        &self,
        project: &str,
        client: AccountClient,
    ) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT p.account_id FROM project_accounts p JOIN accounts a ON a.id = p.account_id
             WHERE p.project_id = ?1 AND a.client = ?2
             ORDER BY p.position, p.account_id LIMIT 1",
            params![project, enum_text(client)?],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn account_live_terminals(&self, id: &str) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT t.id FROM terminals t
             WHERE t.state IN ('starting', 'running')
               AND (EXISTS (
                 SELECT 1 FROM terminal_accounts b WHERE b.terminal_id = t.id AND b.account_id = ?1
               ) OR EXISTS (
                 SELECT 1 FROM generations g WHERE g.terminal_id = t.id AND g.n = t.generation
                   AND json_extract(g.launch, '$.account_id') = ?1
               ))
             ORDER BY t.id",
            [id],
            |row| Ok(row.get(0)?),
        )
    }

    /// The live terminals of an account as a person knows them: the agent's title, or the name they
    /// gave the terminal, and the project.
    pub(crate) fn account_live_agents(&self, id: &str) -> Result<Vec<OwnSkillsAgent>, StoreError> {
        self.account_live_terminals(id)?
            .iter()
            .map(|terminal| self.account_terminal_name(terminal).map(|(_, name)| name))
            .collect()
    }

    pub(crate) fn account_terminal_name(
        &self,
        terminal: &str,
    ) -> Result<(bool, OwnSkillsAgent), StoreError> {
        Ok(self.connection.query_row(
            "SELECT COALESCE(r.legacy_title, r.title, t.title_user) AS name, p.name AS project,
                    t.role_id IS NOT NULL AS is_role
             FROM terminals t LEFT JOIN roles r ON r.id = t.role_id
             LEFT JOIN projects p ON p.id = t.project_id WHERE t.id = ?1",
            [terminal],
            |row| {
                Ok((
                    row.get("is_role")?,
                    OwnSkillsAgent {
                        name: row.get("name")?,
                        project: row.get("project")?,
                    },
                ))
            },
        )?)
    }

    pub(crate) fn history_session_account(
        &self,
        client: AccountClient,
        session: &str,
    ) -> Result<Option<String>, StoreError> {
        let found: Option<(String, u64, String)> = read_one(
            &self.connection,
            "SELECT g.terminal_id, g.n, json_extract(g.launch, '$.account_id') FROM generations g
             JOIN terminals t ON t.id = g.terminal_id
             LEFT JOIN roles r ON r.id = t.role_id
             WHERE json_extract(g.launch, '$.client') = ?1
               AND length(json_extract(g.launch, '$.account_id')) > 0
               AND (json_extract(g.launch, '$.session_id') = ?2
                 OR json_extract(g.launch, '$.adapter.binding.session.id') = ?2
                 OR EXISTS (SELECT 1 FROM json_each(g.launch, '$.adapter.leased_sessions') WHERE value = ?2)
                 OR (json_extract(r.session, '$.id') = ?2 AND g.n = t.generation))
             ORDER BY g.started_at DESC, g.n DESC, g.terminal_id LIMIT 1",
            params![enum_text(client)?, session],
            |row| Ok((row.get(0)?, super::entities::unsigned(row.get(1)?)?, row.get(2)?)),
        )?;
        let Some((terminal, attempted, account)) = found else {
            return Ok(None);
        };
        let source = self.conversation_generation(&terminal, attempted, client, Some(session))?;
        if source == attempted {
            return Ok(Some(account));
        }
        Ok(self
            .claude_account(&terminal, source)?
            .map(|binding| binding.account_id))
    }

    /// Weighted tokens on an account (accounts.md 4.4): the project's own from
    /// the bucket hour `from.0` onwards and the other projects' from `from.1`
    /// onwards. The weights are scaled by 20 to stay whole: input 20, cache
    /// write 25, cache read 2, and `output_weight` for output.
    pub(crate) fn account_usage_weights(
        &self,
        account: &str,
        project: &str,
        (from, others_from): (Millis, Millis),
        output_weight: i64,
    ) -> Result<(i64, i64), StoreError> {
        // The sums come from the ledger; the weights are applied in Rust with checked
        // arithmetic, the same function `usage.limits` uses on its single scan.
        let rows = read_many(
            &self.connection,
            "SELECT project_id, hour, sum(input_tokens) AS input,
                    sum(cache_write_tokens) AS cache_write, sum(cache_read_tokens) AS cache_read,
                    sum(output_tokens) AS output
             FROM usage_buckets WHERE account_id = ?1 AND hour >= min(?2, ?3)
             GROUP BY project_id, hour",
            params![account, from, others_from],
            |row| {
                Ok(super::usage::WeightRow {
                    account_id: String::new(),
                    project_id: row.get("project_id")?,
                    hour: row.get("hour")?,
                    input: row.get("input")?,
                    cache_write: row.get("cache_write")?,
                    cache_read: row.get("cache_read")?,
                    output: row.get("output")?,
                })
            },
        )?;
        super::usage::weighted_sums(&rows, project, (from, others_from), output_weight)
    }

    pub(crate) fn project_share_percent(&self, project: &str) -> Result<Option<u8>, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT limit_share_percent FROM project_account_settings WHERE project_id = ?1",
            [project],
            |row| Ok(row.get::<_, Option<u8>>(0)?),
        )?
        .flatten())
    }

    pub(crate) fn live_account_generations(
        &self,
        id: &str,
    ) -> Result<Vec<(String, u64)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT t.id, t.generation FROM terminals t JOIN generations g
             ON g.terminal_id = t.id AND g.n = t.generation
             WHERE t.state IN ('starting', 'running')
               AND json_extract(g.launch, '$.account_id') = ?1",
            [id],
            |row| Ok((row.get(0)?, unsigned(row.get(1)?)?)),
        )
    }

    pub(crate) fn has_live_claude_account(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM terminals t JOIN generations g ON g.terminal_id = t.id AND g.n = t.generation
                WHERE t.state IN ('starting', 'running') AND t.role_id IS NOT NULL
                AND json_extract(g.launch, '$.account_id') = ?1
            )",
            [id],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn project_accounts(
        &self,
        project: &str,
    ) -> Result<AccountProjectSettings, StoreError> {
        let limit_share_percent = self.project_share_percent(project)?;
        let auto_move = self.limit_policy(Some(project))?.effective.moves();
        let allowed = account_plan::read_primary(&self.connection, project)?
            .into_iter()
            .map(|entry| entry.account)
            .collect();
        Ok(AccountProjectSettings {
            project_id: project.into(),
            auto_move,
            limit_share_percent,
            allowed,
        })
    }

    pub(crate) fn replace_project_accounts(
        &mut self,
        settings: &AccountProjectSettings,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        replace_project_accounts(&tx, settings)?;
        tx.commit()?;
        Ok(())
    }

    /// The project's saved plan. Creation copies the owner's template into that plan.
    /// An empty plan stays empty.
    pub fn effective_account_plan(
        &self,
        project: &str,
    ) -> Result<EffectiveAccountPlan, StoreError> {
        let saved = self.project_account_plan_in_snapshot(project)?;
        Ok(EffectiveAccountPlan {
            source: match saved.mode {
                AccountPlanMode::Managed => AccountPlanSource::Project,
                AccountPlanMode::Legacy => AccountPlanSource::Legacy,
            },
            revision: saved.revision,
            plan: saved.adoption_draft(),
        })
    }

    /// Whether ADE has ever registered the account, removed ones included.
    pub(crate) fn knows_account(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM accounts WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?)
    }

    /// New sessions on an account since `since`, oldest first, each with whether its admission is
    /// still pending. A pending one counts whatever its age. A resumed session and a spawn that
    /// failed are no new session.
    pub(crate) fn account_session_starts(
        &self,
        id: &str,
        since: Millis,
    ) -> Result<Vec<(Millis, bool)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT started_at, state = 'spawning' AS pending FROM generations
             WHERE json_extract(launch, '$.account_id') = ?1
               AND (state = 'spawning' OR started_at > ?2)
               AND COALESCE(json_extract(launch, '$.adapter.binding.session_mode'), 'new') = 'new'
               AND COALESCE(end_reason, '') <> 'spawn_failed'
             ORDER BY started_at, terminal_id, n",
            params![id, since],
            |row| Ok((row.get("started_at")?, row.get("pending")?)),
        )
    }

    pub(crate) fn has_managed_account_plan(&self, project: &str) -> Result<bool, StoreError> {
        account_plan::is_managed(&self.connection, project)
    }

    pub(crate) fn account_affected_projects(
        &self,
        id: &str,
    ) -> Result<Vec<AccountProjectSettings>, StoreError> {
        let projects: Vec<String> = read_many(
            &self.connection,
            "SELECT p.project_id FROM project_accounts p
             LEFT JOIN project_account_settings s ON s.project_id = p.project_id
             WHERE p.account_id = ?1 AND COALESCE(s.plan_mode, 'legacy') = 'legacy'
             ORDER BY p.project_id",
            [id],
            |row| Ok(row.get(0)?),
        )?;
        projects
            .into_iter()
            .map(|project_id| {
                let mut settings = self.project_accounts(&project_id)?;
                settings.allowed.retain(|entry| entry.account_id != id);
                Ok(settings)
            })
            .collect()
    }

    pub(crate) fn change_accounts(&mut self, changes: &[Change<'_>]) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        apply_changes(&tx, changes)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn revoke_claude_copy_account(&self, id: &str) -> Result<(), StoreError> {
        self.connection.execute(
            "DELETE FROM project_claude_copy_accounts WHERE account_id = ?1",
            [id],
        )?;
        Ok(())
    }
}

pub(super) fn replace_project_accounts(
    connection: &Connection,
    settings: &AccountProjectSettings,
) -> Result<(), StoreError> {
    let project = &settings.project_id;
    let changed = connection.execute(
        "INSERT INTO project_account_settings (project_id, auto_move, limit_share_percent, revision)
         VALUES (?1, ?2, ?3, 1) ON CONFLICT (project_id) DO UPDATE SET
         auto_move = excluded.auto_move, limit_share_percent = excluded.limit_share_percent,
         revision = revision + 1 WHERE plan_mode = 'legacy'",
        params![project, settings.auto_move, settings.limit_share_percent],
    )?;
    if changed == 0 {
        return Err(StoreError::ManagedAccountPlan);
    }
    super::limit_policy::put_explicit_action(connection, project, settings.auto_move)?;
    account_plan::replace_primary(
        connection,
        project,
        settings.allowed.iter().map(|entry| (entry, None, None)),
    )?;
    connection.execute(
        "DELETE FROM project_claude_copy_accounts WHERE project_id = ?1 AND account_id NOT IN (
           SELECT account_id FROM project_accounts WHERE project_id = ?1
         )",
        [project],
    )?;
    Ok(())
}

pub(super) fn set_terminal_accounts(
    connection: &Connection,
    terminal: &str,
    bindings: &[AccountBinding],
) -> Result<(), StoreError> {
    connection.execute(
        "DELETE FROM terminal_accounts WHERE terminal_id = ?1",
        [terminal],
    )?;
    for binding in bindings {
        connection.execute(
            "INSERT INTO terminal_accounts (terminal_id, client, account_id, resolved_by) VALUES (?1, ?2, ?3, ?4)",
            params![terminal, enum_text(binding.client)?, binding.account_id, enum_text(binding.resolved_by)?],
        )?;
    }
    Ok(())
}

fn write_charge_evidence(
    connection: &Connection,
    id: &str,
    at: Millis,
    contradicted: bool,
    evidence: &Evidence,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE accounts SET updated_at = MAX(updated_at, ?2),
            extra_charge_contradicted = ?3,
            extra_charge_evidence = json_set(COALESCE(extra_charge_evidence, ?4),
                '$.program', json_extract(?4, '$.program'))
         WHERE id = ?1",
        params![id, at, contradicted, to_json(evidence)?],
    )?;
    Ok(())
}

fn account(row: &Row<'_>, fresh_ms: i64) -> Result<AccountRecord, StoreError> {
    let client: AccountClient = from_text(row, "client")?;
    if client
        .stored_definition(row.get("adapter_version")?)
        .is_none()
    {
        return Err(StoreError::InvalidData(
            "unsupported account adapter version",
        ));
    }
    let canonical: CanonicalPath = from_text(row, "home_canonical")?;
    let created_at = row.get("created_at")?;
    let updated_at = row.get("updated_at")?;
    let stored: Option<StoredLimits> = optional_json(row, "reading")?;
    let limit_failure = match stored.as_ref().and_then(StoredLimits::reason) {
        Some(why) => Some((why, row.get("read_at")?)),
        None => None,
    };
    let binding: Option<StoredAccountKey> = optional_json(row, "key_binding")?;
    let (key, payer_ref) = binding.map_or((None, None), |mut binding| {
        binding.key.slot = binding.slot;
        binding.key.replaced_at = binding.replaced_at;
        binding.key.check_requested_at = binding.check_requested_at;
        binding.key.check_accepted_at = binding.check_accepted_at;
        (Some(binding.key), binding.payer_ref)
    });
    let person = from_text(row, "overage")?;
    let mut record = AccountRecord {
        account: Account {
            id: row.get("id")?,
            client,
            label: row.get("label")?,
            kind: from_text(row, "kind")?,
            key,
            payer_ref,
            spending: super::spending::read_policy(row)?,
            limit_ceiling_percent: row.get("limit_ceiling_percent")?,
            overage: person,
            extra_charges: None,
            antigravity_google_cloud: false,
            home: AccountHome {
                path: row.get("home_path")?,
                canonical_path: Some(canonical.as_str().into()),
                location: from_text(row, "home_location")?,
                origin: from_text(row, "home_origin")?,
                state: HomeState::Ok,
                changed: false,
                signed_in_as: None,
            },
            is_default: row.get("is_default")?,
            sign_in: from_json(row, "sign_in")?,
            limits: stored
                .as_ref()
                .filter(|stored| stored.failure.is_none() || !stored.reading.windows.is_empty())
                .map(|stored| stored.reading.clone()),
            ceiling: None,
            projection: from_text(row, "projection")?,
            projection_state: None,
            created_at: timestamp(created_at),
            updated_at: timestamp(updated_at),
        },
        charges: Answers {
            person: Some(person),
            evidence: optional_json(row, "extra_charge_evidence")?.unwrap_or_default(),
            codex_top_up: optional_text(row, "codex_top_up")?,
            contradicted: row.get("extra_charge_contradicted")?,
            fresh_ms,
        },
        limit_failure,
        canonical,
        file_id: from_text(row, "home_file_id")?,
        sole_writer_confirmed_at: row.get("sole_writer_confirmed_at")?,
        created_at,
        updated_at,
        removed_at: row.get("removed_at")?,
        profile_retired: row.get("profile_retired")?,
    };
    record
        .charges
        .reconcile(&mut record.account, crate::supervisor::now(), fresh_ms);
    Ok(record)
}

fn limit_evidence_time(reading: &AccountLimitReading, asked: Option<Millis>) -> Option<Millis> {
    let sample = parse_limit_timestamp(&reading.read_at);
    if matches!(
        reading.source,
        LimitSource::ClaudeStatusline | LimitSource::QwenQuotaError
    ) {
        return sample;
    }
    sample.zip(asked).map(|(sample, asked)| sample.min(asked))
}

#[derive(Serialize, Deserialize)]
struct StoredAccountKey {
    key: AccountKey,
    #[serde(skip_serializing_if = "Option::is_none")]
    payer_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    slot: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replaced_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    check_requested_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    check_accepted_at: Option<i64>,
}

pub(super) fn put(connection: &Connection, row: &AccountRecord) -> Result<(), StoreError> {
    put_account(connection, row)?;
    Ok(())
}

fn sign_in_rebound(before: &AccountSignIn, after: &AccountSignIn) -> bool {
    after.state == crate::wire::accounts::SignInState::SignedIn
        && (before.identity.is_some() && before.identity != after.identity
            || before.method.is_some() && before.method != after.method)
}

fn has_account_reading(connection: &Connection, id: &str) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM account_readings WHERE account_id = ?1)",
        [id],
        |row| row.get(0),
    )?)
}

fn put_account(connection: &Connection, row: &AccountRecord) -> Result<usize, StoreError> {
    let account = &row.account;
    let binding = account
        .key
        .as_ref()
        .map(|key| {
            to_json(&StoredAccountKey {
                key: AccountKey {
                    cleanup_pending: false,
                    cleanup_op_id: None,
                    ..key.clone()
                },
                payer_ref: account.payer_ref.clone(),
                slot: key.slot,
                replaced_at: key.replaced_at,
                check_requested_at: key.check_requested_at,
                check_accepted_at: key.check_accepted_at,
            })
        })
        .transpose()?;
    let written = connection.execute(
        "INSERT INTO accounts
         (id, client, label, kind, overage, home_path, home_canonical, home_file_id,
          home_location, home_origin, is_default, projection, sole_writer_confirmed_at,
          sign_in, created_at, updated_at, removed_at, limit_ceiling_percent, adapter_version, profile_retired,
          codex_top_up, extra_charge_contradicted, extra_charge_evidence, key_binding)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)
         ON CONFLICT(id) DO UPDATE SET
          label = excluded.label, kind = excluded.kind, overage = excluded.overage,
          limit_ceiling_percent = excluded.limit_ceiling_percent,
          home_path = excluded.home_path, home_canonical = excluded.home_canonical,
          home_file_id = excluded.home_file_id, home_location = excluded.home_location,
          home_origin = excluded.home_origin, is_default = excluded.is_default,
          projection = excluded.projection, sole_writer_confirmed_at = excluded.sole_writer_confirmed_at,
          sign_in = excluded.sign_in, updated_at = excluded.updated_at, removed_at = excluded.removed_at,
          profile_retired = excluded.profile_retired, codex_top_up = excluded.codex_top_up,
          extra_charge_contradicted = excluded.extra_charge_contradicted,
          extra_charge_evidence = CASE
            WHEN accounts.home_file_id = excluded.home_file_id
              AND excluded.removed_at IS NULL AND excluded.profile_retired = 0
              AND json_type(accounts.extra_charge_evidence, '$.undated_limit_wait') = 'object'
            THEN json_set(excluded.extra_charge_evidence, '$.undated_limit_wait',
                          json_extract(accounts.extra_charge_evidence, '$.undated_limit_wait'))
            ELSE json_remove(excluded.extra_charge_evidence, '$.undated_limit_wait') END,
          key_binding = CASE
            WHEN json_extract(accounts.key_binding, '$.refusal_notified') = 1
             AND json_extract(accounts.key_binding, '$.slot') = json_extract(excluded.key_binding, '$.slot')
            THEN json_set(excluded.key_binding, '$.refusal_notified', json('true'))
            ELSE excluded.key_binding END
         WHERE accounts.profile_retired = 0 OR excluded.profile_retired = 1",
        params![
            account.id, enum_text(account.client)?, account.label, enum_text(account.kind)?,
            enum_text(row.charges.person(account))?, account.home.path, row.canonical.as_str(),
            row.file_id.as_str(), enum_text(account.home.location)?, enum_text(account.home.origin)?,
            account.is_default, enum_text(account.projection)?, row.sole_writer_confirmed_at,
            to_json(&account.sign_in)?, row.created_at, row.updated_at, row.removed_at,
            account.limit_ceiling_percent, account.client.definition().adapter.version(),
            row.profile_retired,
            row.charges.codex_top_up.map(enum_text).transpose()?,
            row.charges.contradicted,
            to_json(&row.charges.evidence)?,
            binding,
        ],
    )?;
    if row.removed_at.is_some() || row.profile_retired {
        super::limit_policy::clear_account_stops(connection, &row.account.id)?;
    }
    Ok(written)
}

pub(super) fn clear_preferences(connection: &Connection, id: &str) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO project_account_settings (project_id, revision)
         SELECT project_id, 1 FROM project_accounts WHERE account_id = ?1
         ON CONFLICT (project_id) DO UPDATE SET revision = revision + 1 WHERE plan_mode = 'legacy'",
        [id],
    )?;
    connection.execute(
        "DELETE FROM project_accounts WHERE account_id = ?1 AND NOT EXISTS (
            SELECT 1 FROM project_account_settings s
            WHERE s.project_id = project_accounts.project_id AND s.plan_mode = 'managed'
         )",
        [id],
    )?;
    connection.execute("DELETE FROM role_accounts WHERE account_id = ?1", [id])?;
    Ok(())
}
