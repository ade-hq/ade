#!/usr/bin/env python3
"""ADE-861 red probe, for a probe branch only: breaks one rule at a time and requires the cases that
hold it to go red."""
import pathlib
import re
import subprocess
import sys

STOP = "crates/ade-core/src/pty/return_stop.rs"
WAKE = "crates/ade-core/src/pty/mail_wake.rs"
MONITOR = "crates/ade-core/src/agents/opencode/monitor.rs"

PROBES = [
    ("an answer counts by when the state was seen", WAKE,
     "answered.max(process.writer.typed().unwrap_or_default())",
     "answered\n        .max(process.mail_wake.waited.load(Ordering::Acquire))\n"
     "        .max(process.writer.typed().unwrap_or_default())",
     ["an_early_yes_that_is_heard_late_does_not_keep_an_opencode_worker"]),
    ("an answer counts by when it was heard", WAKE,
     "state.replied = replied;\n        if let Some(at) = replied {\n"
     "            process.mail_wake.person_answered(at);",
     "state.replied = replied;\n        if let Some(_) = replied {\n"
     "            process.mail_wake.person_answered(crate::supervisor::now());",
     ["an_early_yes_that_is_heard_late_does_not_keep_an_opencode_worker"]),
    ("an answer after the hand-in gives nothing up", WAKE,
     "if state.replied != replied {", "if state.replied != replied && false {",
     ["a_yes_after_the_hand_in_leaves_an_opencode_worker_running"]),
    ("a request after the hand-in gives nothing up", STOP,
     "person_did(process).max(asked)", "person_did(process).max(asked.min(0))",
     ["a_request_after_the_hand_in_leaves_an_opencode_worker_running"]),
    ("the server is not asked before the stop", STOP,
     "if !server_agrees(process, &adapter, over, time) {",
     "if false && !server_agrees(process, &adapter, over, time) {",
     ["a_turn_the_server_already_runs_again_keeps_an_opencode_worker"]),
    ("a compaction counts as the end of the turn", MONITOR,
     'Some("session.execution.succeeded") => Turn::Succeeded,',
     'Some("session.execution.succeeded" | "session.compaction.ended") => Turn::Succeeded,',
     ["a_subagents_end_and_a_compaction_stop_nothing"]),
    ("a subagent's end counts as the end of the turn", MONITOR,
     "let shown = state.shown(launch) == id;",
     'let shown = state.shown(launch) == id || id == "ses_helper";',
     ["a_subagents_end_and_a_compaction_stop_nothing"]),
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
