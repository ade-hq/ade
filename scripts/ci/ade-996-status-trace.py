from pathlib import Path

root = Path("crates/ade-core/src")

def edit(file, old, new, count=1):
    path = root / file
    source = path.read_text(encoding="utf-8")
    assert source.count(old) >= count, (file, old)
    path.write_text(source.replace(old, new, count), encoding="utf-8", newline="\n")

duty = "supervisor/duty.rs"
edit(duty, "                episode.due_at.is_none_or(|due| due <= at)\n                    || newer_evidence(service, &store.lock().expect(\"store poisoned\"), &episode)",
     """                let clock = episode.due_at.is_none_or(|due| due <= at);
                let newer = newer_evidence(service, &store.lock().expect("store poisoned"), &episode);
                if clock || newer {
                    eprintln!("ADE996 wake role={} clock={} newer_evidence={} why={:?} at={} due={:?} checked={:?}",
                        episode.role_id, clock, newer, episode.wait_reason, at, episode.due_at, episode.checked_at);
                }
                clock || newer""")
edit(duty, "            return true;\n        }\n    } else if reason != Some(\"busy\")",
     """            eprintln!("ADE996 newer_evidence own account={account} checked={checked} reason={reason:?}");
            return true;
        }
    } else if reason != Some("busy")""")
edit(duty, "        return Ok(ResetProof::Reading(read));",
     """        eprintln!("ADE996 reset_proof reading role={} account={account} cutoff={since}", episode.role_id);
        return Ok(ResetProof::Reading(read));""")
edit(duty, "    if since > now()\n        || read_after",
     """    eprintln!("ADE996 reset_proof without_reading role={} account={account} cutoff={since} now={} read_after={read_after} unaskable={}",
        episode.role_id, now(), cannot_be_asked(&row));
    if since > now()
        || read_after""")

recovery = "pty/lifecycle/roles/recovery.rs"
edit(recovery, '        if let Some((reason, _)) = blockers.first() {',
     '''        eprintln!("ADE996 recovery gates role={} own={} asked={} by_time={by_time} recorded_reset={recorded_reset:?} verdict={verdict:?} blockers={blockers:?}",
            episode.role_id, account.account.id, heard.limits);
        if let Some((reason, _)) = blockers.first() {''')
edit(recovery, "        let mut launch = match plan_role(",
     """        eprintln!("ADE996 recovery pick own role={} account={} previous_generation={}", episode.role_id, account.account.id, episode.current_generation);
        let mut launch = match plan_role(""")
edit(recovery, "            let pick = match managed_plan::choose_after_reset(",
     """            eprintln!("ADE996 recovery pick successor role={} own={}", episode.role_id, exact.source);
            let pick = match managed_plan::choose_after_reset(""")

accounts = "accounts/limits.rs"
edit(accounts, "    pub(crate) fn read_limits_for_start(&self, id: &str) -> Result<ReadLimitsResult> {",
     """    pub(crate) fn read_limits_for_start(&self, id: &str) -> Result<ReadLimitsResult> {
        eprintln!("ADE996 quota question for start account={id} at={}", now());""")

module = root / "ipc/control/tests/account_plan/standing/stopped_work/own_stops/announced_reset.rs"
code = module.read_text(encoding="utf-8")
if "mod status_line;\n" not in code:
    code = code.replace("mod asked;\n", "mod asked;\nmod status_line;\n", 1)
module.write_text(code, encoding="utf-8", newline="\n")

edit(recovery, "        match told {\n            Ok(()) => {}\n            Err(RouteFailure::Wait(reason)) => return replace(wait(reason, None, false)),",
     """        eprintln!("ADE996 recovery route role={} account={} on_time={on_time} result={}",
            episode.role_id, account.account.id, match &told {
                Ok(()) => "ready",
                Err(RouteFailure::Wait(reason)) => reason,
                Err(RouteFailure::GiveUp(reason)) => reason.code(),
            });
        match told {
            Ok(()) => {}
            Err(RouteFailure::Wait(reason)) => return replace(wait(reason, None, false)),""")

edit("accounts/claude_question.rs", "        if current.account.limits != row.account.limits\n            || ask != Ask::Beside",
     """        eprintln!("ADE996 storing queried Claude reply account={id} at={at} sample={:?} same_reading={}",
            answer.read_at, current.account.limits == row.account.limits);
        if current.account.limits != row.account.limits
            || ask != Ask::Beside""")
