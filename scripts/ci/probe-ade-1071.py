"""Order two genuine updates against the unchanged stopped-tab assertion."""

import json
import os
from pathlib import Path
import subprocess
import sys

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


def exercise(binary, folder):
    order = os.environ["ADE_1071_ORDER"]
    folder.mkdir(parents=True, exist_ok=True)
    run = subprocess.run(
        [binary, CASE, "--exact", "--nocapture"],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        env=dict(os.environ, ADE_1071_TRACE="1"),
        timeout=60,
        check=False,
    )
    output = run.stdout
    (folder / "case.log").write_text(output, encoding="utf-8")
    for line in output.splitlines():
        if not line.startswith(PREFIX):
            print(line, flush=True)
    trace = journal(output)
    diff = "".join(json.dumps(event) + "\n" for event in trace)
    (folder / "case.diff.jsonl").write_text(diff, encoding="utf-8")
    print(diff, end="", flush=True)

    before = next(
        event["ev"]
        for event in trace
        if event["limit_goes_on"] is True
        and event["caller"].endswith("/managed_plan.rs:1282")
    )
    after = next(
        event["ev"]
        for event in trace
        if event["ev"] > before
        and event["limit_goes_on"] is True
        and event["caller"].endswith("/managed_plan.rs:1510")
        and any(
            change["path"] == "/account_move_blocked/skipped"
            and any(skip.get("client_version") == "too_old" for skip in change["after"])
            for change in event["changes"]
        )
    )
    assert f"ADE1071_ORDER replay from update {before}" in output
    if order == "update-first":
        assert run.returncode == 101
        assert "no_account.rs:876:5:" in output and ASSERTION in output
        assert "left: [Bool(true), Bool(true)]" in output
        assert "right: [Bool(true)]" in output
        print(f"Updates {before} and {after} before the read: intended failure at :876.")
    else:
        assert order == "read-first"
        assert run.returncode == 0 and "1 passed; 0 failed;" in output
        assert f"ADE1071_ORDER hold before reply: {after}" in output
        assert any(
            line.startswith("ADE1071_ORDER release after reply ")
            and line.endswith(f": {after}")
            for line in output.splitlines()
        )
        print(f"Update {before} before the read, {after} after its reply: case passed.")


if __name__ == "__main__":
    exercise(sys.argv[1], Path(sys.argv[2]))
