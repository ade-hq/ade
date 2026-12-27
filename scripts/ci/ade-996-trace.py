"""Instrument one Codex resume case in CI on either pinned source tree."""

from pathlib import Path
from sys import argv

CORE = Path("crates/ade-core/src")


def change(path, edits):
    path = CORE / path
    source = path.read_text(encoding="utf-8")
    for before, after in edits:
        assert source.count(before) == 1, (path, before)
        source = source.replace(before, after)
    path.write_text(source, encoding="utf-8", newline="\n")


if argv[1:] == ["without-status-reset-time"]:
    change("agents/standing.rs", [
        ("fn over(&self, reading: &AccountLimitReading, evidence_at: i64, sample: i64)",
         "fn over(&self, reading: &AccountLimitReading, _evidence_at: i64, sample: i64)"),
        ("        evidence_at >= self.resets_at\n            && match reading", "        match reading"),
    ])
    raise SystemExit


change("ipc/control/tests/account_plan.rs", [
    ("mod role_profile;", "mod reading_questions;\nmod role_profile;"),
])

change("ipc/control/tests/account_plan/open_code.rs", [
    ("/// The role's running agent and its accounts", "mod reading_time;\n\n/// The role's running agent and its accounts"),
])

change("ipc/control/tests/account_plan/standing/stopped_work/own_stops/command/antigravity.rs", [
    ("use super::*;\n", "use super::*;\nmod reading_time;\n"),
])

change("ipc/control/tests/account_plan/standing/restart.rs", [
    ("use ade_platform::Signal;\n", "use ade_platform::Signal;\n\nmod claude_reading_time;\nmod reading_time;\n"),
])


change("accounts/limits.rs", [
    ("    pub(crate) fn read_account_limits(", "    #[track_caller]\n    pub(crate) fn read_account_limits("),
    ("    pub(crate) fn read_limits_beside_session(", "    #[track_caller]\n    pub(crate) fn read_limits_beside_session("),
    ("    pub(crate) fn read_limits_for_start(", "    #[track_caller]\n    pub(crate) fn read_limits_for_start("),
    *[
        (f"self.read_limits(id, Beside::{where})",
         f"self.read_limits(id, Beside::{where}, std::panic::Location::caller(), false)")
        for where in ("Never", "Standing", "Start")
    ],
    ("    fn read_limits(&self, id: &str, beside: Beside) -> Result<ReadLimitsResult> {",
     """    #[cfg(test)]
    pub(crate) fn ade_996_force_codex_read(&self, id: &str) -> Result<ReadLimitsResult> {
        self.read_limits(id, Beside::Never, std::panic::Location::caller(), true)
    }

    fn read_limits(
        &self,
        id: &str,
        beside: Beside,
        caller: &'static std::panic::Location<'static>,
        force: bool,
    ) -> Result<ReadLimitsResult> {"""),
    ("            if failure_age\n                .or(reading_age)\n                .is_some_and(|age| age < self.accounts.limits.min_interval_ms)\n            {",
     """            if !force && failure_age
                .or(reading_age)
                .is_some_and(|age| age < self.accounts.limits.min_interval_ms)
            {
                if row.account.client == AccountClient::Codex {
                    eprintln!("ADE996 throttle account={id} caller={caller} at={at} age={reading_age:?}");
                }"""),
    ("        let windows = codex::read_report(&self.platform, &row, self.accounts.vendor_timeout)",
     """        let asked_at = now();
        let windows = codex::read_report(&self.platform, &row, self.accounts.vendor_timeout)"""),
    ("            reading.codex_reset_grants = reset_grants;",
     """            reading.codex_reset_grants = reset_grants;
            eprintln!(
                "ADE996 answer account={id} caller={caller} forced={force} asked_at={asked_at} stamp={at} verdict={:?} windows={:?}",
                reading.verdict, reading.windows
            );"""),
])

change("store/accounts.rs", [
    ("    pub(crate) fn save_account_limits(",
     "    #[track_caller]\n    pub(crate) fn save_account_limits("),
    ("        self.save_limit_state(row, reading, None, at)",
     """        let trace = if row.account.client == AccountClient::Codex {
            Some(format!("{reading:?}"))
        } else {
            None
        };
        let changed = self.save_limit_state(row, reading, None, at)?;
        if changed && let Some(trace) = trace {
            let caller = std::panic::Location::caller();
            eprintln!("ADE996 stored account={} caller={caller} at={at} reading={trace}", row.account.id);
        }
        Ok(changed)"""),
])

change("store/claude.rs", [
    ("        let read_reset = |since| {\n            reading\n                .as_ref()\n                .and_then(|reading| crate::agents::standing::read_reset(reading, since))\n        };",
     """        let codex = binding.client == AccountClient::Codex;
        let trace = |branch: &str, n: u64| {
            if codex {
                eprintln!("ADE996 limit branch={branch} terminal={terminal} resume={generation} past={n} account={account:?}");
            }
        };
        let read_reset = |since| {
            let reset = reading
                .as_ref()
                .and_then(|reading| crate::agents::standing::read_reset(reading, since));
            if codex {
                eprintln!("ADE996 read_reset terminal={terminal} since={since} reset={reset:?} reading={reading:?}");
            }
            reset
        };"""),
    ("            ) else {\n                return Ok(None);\n            };\n            if past.binding.client != binding.client || past.binding.session.id != binding.id {\n                return Ok(None);\n            }",
     """            ) else {
                trace("missing_generation", n);
                return Ok(None);
            };
            if past.binding.client != binding.client || past.binding.session.id != binding.id {
                trace("different_session", n);
                return Ok(None);
            }"""),
    ("            if n + 1 == generation\n                && same",
     """            if codex {
                eprintln!(
                    "ADE996 generation terminal={terminal} sub={n} same_account={same} ended_at={:?} ended_in={:?} state={:?} state_since={} own_turn_end={ended:?} saved_turn_end={:?} bound_at={:?} mark_reset={:?}",
                    row.ended_at, past.ended_in, past.binding.state, past.binding.state_since,
                    past.turn.end.as_ref().map(|end| end.at), past.binding.session.bound_at,
                    mark.resets_at,
                );
            }
            if n + 1 == generation
                && same"""),
    ("                    return Ok(Some(carried.clone()));\n                }\n                let since",
     """                    trace("live_carried", n);
                    return Ok(Some(carried.clone()));
                }
                let since"""),
    ("                return Ok(since.and_then(|since| {\n                    let resets_at = past",
     """                let limit = since.and_then(|since| {
                    let resets_at = past"""),
    ("                }));\n            }\n            if same {\n                resets_at",
     """                });
                trace(if limit.is_some() { "live_limit" } else { "live_no_reset" }, n);
                return Ok(limit);
            }
            if same {
                resets_at"""),
    ("            if !past.began_turn() && !codex_turn {\n                continue;\n            }\n            if !same || past.ended_in != Some(AdapterState::AtLimit) {\n                return Ok(None);\n            }",
     """            if !past.began_turn() && !codex_turn {
                trace("past_had_no_turn", n);
                continue;
            }
            if !same || past.ended_in != Some(AdapterState::AtLimit) {
                trace(if same { "past_ended_outside_limit" } else { "different_account" }, n);
                return Ok(None);
            }"""),
    ("            return Ok(since.and_then(|since| {\n                let resets_at = resets_at.or_else(|| read_reset(since))?;",
     """            let limit = since.and_then(|since| {
                let resets_at = resets_at.or_else(|| read_reset(since))?;"""),
    ("            }));\n        }\n        Ok(None)\n    }\n\n    /// Whether a move",
     """            });
            trace(if limit.is_some() { "ended_limit" } else { "ended_no_reset" }, n);
            return Ok(limit);
        }
        trace("no_older_turn", 0);
        Ok(None)
    }

    /// Whether a move"""),
])

change("pty/lifecycle/roles.rs", [
    ("                held_dispatch_for_reset = !can_continue;",
     """                if binding.client == AccountClient::Codex {
                    eprintln!("ADE996 prompt terminal={} generation={} reset={} can_continue={can_continue}", row.id, row.generation, limit.resets_at);
                }
                held_dispatch_for_reset = !can_continue;"""),
    ("            } else {\n                *output = mail;",
     """            } else {
                if binding.client == AccountClient::Codex {
                    eprintln!("ADE996 prompt terminal={} generation={} no_carried_limit", row.id, row.generation);
                }
                *output = mail;"""),
])

change("ipc/control/tests/account_plan.rs", [
    ("        ).unwrap();\n    }\n\n    fn catalogue",
     """        ).unwrap();
        if self.client == AccountClient::Codex {
            eprintln!("ADE996 fixture write account={} percent={percent} read_at={at} reset={reset}", self.id);
        }
    }

    fn catalogue"""),
])

change("ipc/control/tests/account_plan/dispatch_wake.rs", [
    ("    let (held, launch) = team.resume(&worker, &launches).await;\n    assert_eq!(launch.session, first.session);\n    assert_eq!(\n        launch.args.last(),",
     """    if std::env::var_os("ADE_996_FORCE_20").is_some() {
        core.service().ade_996_force_codex_read(&account.id).unwrap();
        let raw: String = core.db().query_row(
            "SELECT reading FROM account_readings WHERE account_id = ?1",
            [&account.id],
            |row| row.get(0),
        ).unwrap();
        let raw: Value = serde_json::from_str(&raw).unwrap();
        let reading = raw.get("reading").unwrap_or(&raw);
        assert_eq!(reading["windows"][0]["used_percent"], 20, "{reading}");
        eprintln!("ADE996 control confirmed 20 before resume account={}", account.id);
    }
    let (held, launch) = team.resume(&worker, &launches).await;
    assert_eq!(launch.session, first.session);
    assert_eq!(
        launch.args.last(),"""),
    ('    writeln!(file, "{stopped}").unwrap();\n    wait("Codex reports its limit",',
     """    writeln!(file, "{stopped}").unwrap();
    eprintln!("ADE996 fixture rollout account={} ended={}", account.id, stopped["timestamp"]);
    wait("Codex reports its limit","""),
])
