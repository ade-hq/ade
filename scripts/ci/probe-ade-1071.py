"""Repeat the unchanged stopped-tab case and retain comparable journal traces."""

import json
import os
from pathlib import Path
import subprocess
import sys
import time

CASE = (
    "ipc::control::tests::account_plan::standing::stopped_work::no_account::"
    "the_limit_tab_follows_a_successor_without_a_retry_date"
)
ASSERTION = "switching on moves sends the stopped tab with its known successor"
PREFIX = "ADE1071 "


def changes(before, after, path=""):
    if isinstance(before, dict) and isinstance(after, dict):
        for key in sorted(before.keys() | after.keys()):
            pointer = path + "/" + key.replace("~", "~0").replace("/", "~1")
            if key not in before:
                yield {"path": pointer, "op": "add", "after": after[key]}
            elif key not in after:
                yield {"path": pointer, "op": "remove", "before": before[key]}
            else:
                yield from changes(before[key], after[key], pointer)
    elif type(before) is not type(after) or before != after:
        yield {"path": path, "op": "change", "before": before, "after": after}


def journal(output):
    traces = [
        json.loads(line[len(PREFIX) :])
        for line in output.splitlines()
        if line.startswith(PREFIX)
    ]
    traces.sort(key=lambda trace: trace["ev"])
    workers = {
        trace["terminal"]["id"]
        for trace in traces
        if trace["name"] == "terminal.added"
        and (trace["terminal"].get("title_user") or trace["terminal"]["title"]).lower()
        == "worker"
    }
    if len(workers) != 1:
        raise ValueError(f"Expected one worker tab, found {len(workers)}")
    worker = workers.pop()
    previous = None
    result = []
    for trace in traces:
        terminal = trace.pop("terminal")
        if terminal["id"] != worker:
            continue
        trace["tab"] = worker
        trace["limit_goes_on"] = terminal.get("limit_goes_on")
        if previous is None:
            trace["first_view"] = terminal
        else:
            trace["changes"] = list(changes(previous, terminal))
        result.append(trace)
        previous = terminal
    if not any(trace["name"] == "terminal.updated" for trace in result):
        raise ValueError("The selected tab had no journaled updates")
    return result


def repeat(binary, stop, folder):
    folder.mkdir(parents=True, exist_ok=True)
    counts = {"passing": 0, "duplicate": 0, "unexpected": 0}
    with (folder / "rounds.tsv").open("w", encoding="utf-8") as index:
        index.write("round\tresult\tworker_updates\n")
        round_no = 0
        while stop - time.time() > 5:
            round_no += 1
            env = dict(os.environ, ADE_1071_TRACE="1")
            try:
                run = subprocess.run(
                    [binary, CASE, "--exact", "--nocapture"],
                    stdout=subprocess.PIPE,
                    stderr=subprocess.STDOUT,
                    text=True,
                    env=env,
                    timeout=min(60, stop - time.time()),
                    check=False,
                )
                output = run.stdout
                if run.returncode == 0 and "1 passed; 0 failed;" in output:
                    result = "passing"
                elif (
                    run.returncode == 101
                    and ASSERTION in output
                    and "left: [Bool(true), Bool(true)]" in output
                    and "right: [Bool(true)]" in output
                ):
                    result = "duplicate"
                else:
                    result = "unexpected"
            except subprocess.TimeoutExpired as exc:
                output = (exc.stdout or b"").decode("utf-8", errors="replace")
                result = "unexpected"
            trace = []
            if result != "unexpected":
                try:
                    trace = journal(output)
                except (ValueError, KeyError) as exc:
                    output += f"\nTrace parsing failed: {exc}\n"
                    result = "unexpected"
            counts[result] += 1
            updates = sum(event["name"] == "terminal.updated" for event in trace)
            print(f"Round {round_no}: {result}, {updates} worker updates", flush=True)
            index.write(f"{round_no}\t{result}\t{updates}\n")
            index.flush()
            if counts[result] == 1:
                (folder / f"{result}.log").write_text(output, encoding="utf-8")
                for line in output.splitlines():
                    if ASSERTION in line or "Trace parsing failed:" in line:
                        print(line, flush=True)
                diff = "".join(json.dumps(event) + "\n" for event in trace)
                (folder / f"{result}.diff.jsonl").write_text(diff, encoding="utf-8")
                print(diff, end="", flush=True)
            if counts["passing"] and counts["duplicate"]:
                break
    print(json.dumps(counts), flush=True)
    return int(not (counts["passing"] or counts["duplicate"]) or counts["unexpected"] > 0)


if __name__ == "__main__":
    raise SystemExit(repeat(sys.argv[1], float(sys.argv[2]), Path(sys.argv[3])))
