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
    ("a key does not hold the fence", STOP,
     "if !process.writer.stop_after_return(position) {",
     "if !process.writer.stop_after_return(process.writer.owner_input().position) {",
     ["a_key_during_the_kept_stop_wins_whole"]),
    ("an answer counts by when it was heard", WAKE,
     "state.replied = replied;\n        if let Some(at) = replied {\n"
     "            process.mail_wake.person_answered(at);",
     "state.replied = replied;\n        if let Some(_) = replied {\n"
     "            process.mail_wake.person_answered(crate::supervisor::now());",
     ["an_early_yes_that_is_heard_late_does_not_keep_an_opencode_worker"]),
    ("an answer heard late does not clear the request", MONITOR,
     "&& snapshot.waiting_for.remove(id).is_some()",
     "&& snapshot.waiting_for.get(id).is_some()",
     ["an_early_yes_that_is_heard_late_does_not_keep_an_opencode_worker"]),
    ("a lost answer does not keep the agent", WAKE,
     "lost.is_some_and(|at| at >= since)", "lost.is_some_and(|at| at >= since && false)",
     ["a_request_that_goes_without_its_answer_keeps_an_opencode_worker"]),
    ("an old lost answer keeps the agent", WAKE,
     "lost.is_some_and(|at| at >= since)", "lost.is_some_and(|at| at >= since.min(0))",
     ["a_request_that_went_before_the_hand_in_keeps_no_opencode_worker"]),
    ("an open question gives nothing up", STOP,
     "person_did(process).max(asked)", "person_did(process).max(asked.min(0))",
     ["a_request_after_the_hand_in_leaves_an_opencode_worker_running"]),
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
