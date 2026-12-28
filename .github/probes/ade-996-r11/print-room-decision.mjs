import fs from "node:fs";

const recovery = "crates/ade-core/src/pty/lifecycle/roles/recovery.rs";
const limits = "crates/ade-core/src/accounts/limits.rs";

function replace(file, before, after) {
  const source = fs.readFileSync(file, "utf8");
  if (source.split(before).length !== 2) {
    throw new Error(`Expected one diagnostic anchor in ${file}`);
  }
  fs.writeFileSync(file, source.replace(before, after));
}

const beforeEpisodeConstants = "/// Crash episodes with admitted launches per role in a rolling day.";
replace(recovery, beforeEpisodeConstants, `#[cfg(test)]
fn trace_room_decision(
    stage: &str,
    service: &Service,
    store: &Store,
    episode: &Episode,
    account: &AccountRecord,
) {
    let at = now();
    let reading = account.account.limits.as_ref();
    let mark = store.recovery_mark(&episode.terminal_id, episode.current_generation).unwrap();
    let since = store
        .claude_generation(&episode.terminal_id, episode.current_generation)
        .unwrap()
        .and_then(|state| {
            if state.binding.client == AccountClient::Codex {
                crate::agents::codex_binding::own_turn_ended_at(&state)
            } else {
                state.turn.end.as_ref().map(|end| end.at)
            }
        })
        .or_else(|| {
            store.generation(&episode.terminal_id, episode.current_generation)
                .unwrap().and_then(|row| row.ended_at)
        });
    let asked = store.limits_asked_at(&account.account.id).unwrap();
    let stored = store.limits_stored_at(&account.account.id).unwrap();
    let evidence = reading.and_then(|reading| {
        store.limit_evidence_at(&account.account.id, reading).unwrap()
    });
    let verdict = service.start_verdict(account);
    let older = room_predates_stop(store, episode, account).unwrap();
    let blockers = gate::start_blockers(
        store, account, Some(&episode.project_id), at, service.accounts.limits.fresh_ms,
    ).unwrap();
    let unknown_gate = blockers.iter().any(|(reason, _)| reason.ends_with("_unknown"));
    let unknown = verdict == LimitVerdict::Unknown;
    eprintln!(
        "ROOM DECISION {stage} at={at} generation={} verdict={verdict:?} unknown={unknown} older={older} unknown_gate={unknown_gate} blockers={blockers:?} evidence={evidence:?} asked={asked:?} stored={stored:?} since={since:?} at_limit={} reset={:?} reading={reading:?}",
        episode.current_generation, mark.at_limit, mark.resets_at,
    );
}

${beforeEpisodeConstants}`);

const decision = "        if !told && due.is_none() && !heard.limits && (unknown || older || unknown_gate(&account)?)";
replace(recovery, decision, `        #[cfg(test)]
        {
            let db = store.lock().expect("store poisoned");
            eprintln!(
                "ROOM QUESTION at={} told={told} due={due:?} heard.limits={} unresolved={unresolved}",
                now(), heard.limits,
            );
            trace_room_decision("question", service, &db, episode, &account);
        }
${decision}`);

const chargeQuestion = `                && managed_plan::charge_read_gates(service, &db, &account, &project.id)?.is_some()
            {
                heard.open = Some(Question::Limits(source.clone()));`;
replace(recovery, chargeQuestion, `                && managed_plan::charge_read_gates(service, &db, &account, &project.id)?.is_some()
            {
                #[cfg(test)]
                trace_room_decision("extra charges question", service, &db, episode, &account);
                heard.open = Some(Question::Limits(source.clone()));`);

const check = "        if self.purpose == Purpose::Start && !self.by_time {\n            let unresolved = store";
replace(recovery, check, `        #[cfg(test)]
        if self.purpose == Purpose::Start {
            let due = store.undated_limit_due(&self.account_id).unwrap();
            eprintln!("ROOM ADMISSION at={} by_time={} due={due:?}", now(), self.by_time);
            trace_room_decision("checking stored account", service, store, &self.episode, &account);
            if self.by_time {
                let judged = self.judged(service, &account);
                trace_room_decision("checking after-reset account", service, store, &self.episode, &judged);
            }
        }
${check}`);

const filter = "        let Some(reading) = reading\n            .filter(|reading| reading.verdict_at(at, Some(self.fresh_ms)) != LimitVerdict::Unknown)";
replace(limits, filter, `        #[cfg(test)]
        if let Some(reading) = reading {
            let age = reading.age_ms(at);
            let fresh_ms = self.fresh_ms;
            let effective = reading.verdict_at(at, Some(fresh_ms));
            let expired_windows: Vec<_> = reading.windows.iter().filter_map(|window| {
                let reset = window.resets_at.as_deref()?;
                parse_limit_timestamp(reset).is_none_or(|reset| reset < at)
                    .then_some(window.name.as_str())
            }).collect();
            let closed_windows: Vec<_> = reading.windows.iter().filter(|window| self.closed(window))
                .map(|window| window.name.as_str()).collect();
            let missing_usage: Vec<_> = reading.windows.iter().filter(|window| used(window).is_none())
                .map(|window| window.name.as_str()).collect();
            eprintln!(
                "ROOM VERDICT at={at} age={age:?} fresh_ms={fresh_ms} stored={:?} effective={effective:?} expired_windows={expired_windows:?} closed_windows={closed_windows:?} missing_usage={missing_usage:?} incomplete={} windows={}",
                reading.verdict, reading.incomplete, reading.windows.len(),
            );
        } else {
            eprintln!("ROOM VERDICT at={at} no stored reading");
        }
${filter}`);
