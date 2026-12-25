#!/usr/bin/env python3
"""ADE-861 red probe, for a probe branch only: breaks one rule at a time and requires the cases that
hold it to go red."""
import pathlib
import re
import subprocess
import sys

STOP = "crates/ade-core/src/pty/return_stop.rs"
WAKE = "crates/ade-core/src/pty/mail_wake.rs"
VIEW = "crates/ade-core/src/pty/mod.rs"
CLI = "crates/ade-core/src/cli/roles.rs"
PERSON = "look.person > at || look.unsent"
UNIT = "a_kept_stop_waits_for_the_end_of_the_turn_that_handed_in"

PROBES = [
    ("no kept stop, as on the base", STOP,
     "if !role.client.reports_turn_end() {",
     "if !role.client.reports_turn_end() {\n            return Ok(false);\n        }\n        if false {",
     ["the_shell_of_an_opencode_worker_reads_its_mail_waits_and_hands_in",
      "an_opencode_reviewer_stops_by_itself_after_its_verdict"]),
    ("the end of an older turn counts", STOP,
     "look.over.is_some_and(|over| over >= at)", "look.over.is_some()",
     ["an_end_that_is_not_the_hand_ins_stops_nothing", UNIT]),
    ("the person's input gives nothing up", STOP, PERSON, "look.unsent",
     ["a_key_after_the_hand_in_leaves_an_opencode_worker_running",
      "a_request_after_the_hand_in_leaves_an_opencode_worker_running", UNIT]),
    ("an unsent line gives nothing up", STOP, PERSON, "look.person > at",
     ["an_unsent_line_leaves_an_opencode_worker_running", UNIT]),
    ("no quiet seconds", STOP,
     "if look.quiet { Next::Stops } else { Next::Waits }", "Next::Stops",
     ["a_kept_stop_waits_for_ten_quiet_seconds", UNIT]),
    ("a failed turn does not count", WAKE,
     "(failed || stands(adapter, &state))", "stands(adapter, &state)",
     ["a_failed_turn_after_the_hand_in_stops_an_opencode_worker"]),
    ("nobody is told", STOP,
     "} else if look.now.saturating_sub(at) >= look.bound {", "} else if false {",
     ["a_dispatcher_hears_once_that_a_worker_on_opencode_still_runs",
      "a_server_that_is_gone_holds_no_stop_and_no_next_task", UNIT]),
    ("told twice", STOP,
     "store.apply(&[Change::PutPlainNotice(&notice)])",
     "store.apply(&[Change::PutPlainNotice(&notice), Change::PutPlainNotice(&notice)])",
     ["a_dispatcher_hears_once_that_a_worker_on_opencode_still_runs"]),
    ("mail wakes before the stop", WAKE, "|| process.keeps_stop()\n", "\n",
     ["a_letter_starts_no_turn_before_a_kept_stop"]),
    ("the next task keeps the stop", STOP, "process.stop_evidence().kept = None;", "",
     ["a_next_task_before_the_stop_keeps_an_opencode_worker"]),
    ("no stored stop as it is carried out", STOP,
     ".put_return_stop(&session.id, process.generation, position)\n            .is_err()",
     ".return_stop(&session.id, process.generation)\n            .is_err()",
     ["fixes_that_come_during_the_kept_stop_start_the_worker_again",
      "a_verdict_of_changes_starts_the_stopped_opencode_worker_again"]),
    ("a key does not hold the fence", STOP,
     "if !process.writer.stop_after_return(position) {",
     "if !process.writer.stop_after_return(process.writer.owner_input().position) {",
     ["a_key_during_the_kept_stop_wins_whole"]),
    ("the stop is stored at the acceptance", STOP,
     "evidence.armed = false;",
     "evidence.armed = false;\n            let _ = store.put_return_stop(terminal_id, *generation, 0);",
     ["a_restart_between_hand_in_and_stop_leaves_nothing_pending",
      "a_dispatcher_hears_once_that_a_worker_on_opencode_still_runs"]),
    ("role list does not mark it", VIEW,
     "control.runs_after_hand_in = process",
     "control.runs_after_hand_in = false\n            && process",
     ["a_dispatcher_hears_once_that_a_worker_on_opencode_still_runs"]),
    ("role list does not say it", CLI,
     '["runs_after_hand_in"] == true', '["runs_after_hand_in"] == false',
     ["a_role_that_runs_on_after_its_hand_in_is_named_in_one_line"]),
]


def cargo(names):
    command = ["cargo", "test", "--locked", "-p", "ade-core", "--features", "sandbox", "--lib",
               "--", *names]
    return subprocess.run(command, capture_output=True, text=True)


def main():
    results = []
    for rule, path, old, new, names in PROBES:
        file = pathlib.Path(path)
        source = file.read_text()
        print(f"::group::{rule}", flush=True)
        if source.count(old) != 1:
            results.append((rule, False, f"the anchor stands {source.count(old)} times"))
            print("::endgroup::", flush=True)
            continue
        file.write_text(source.replace(old, new))
        try:
            run = cargo(names)
        finally:
            file.write_text(source)
        print(run.stdout[-12000:])
        print(run.stderr[-6000:])
        print("::endgroup::", flush=True)
        for name in names:
            red = re.search(rf"^test \S*{name} \.\.\. FAILED$", run.stdout, re.M)
            green = re.search(rf"^test \S*{name} \.\.\. ok$", run.stdout, re.M)
            seen = "red" if red else "green" if green else "did not run"
            results.append((rule, bool(red), f"{name}: {seen}"))
    for rule, red, detail in results:
        print(f"{'RED ' if red else 'MISS'} {rule} | {detail}")
    sys.exit(0 if all(red for _, red, _ in results) else 1)


main()
