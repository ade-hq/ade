"""Shared by the probes: client runs inside the namespace `probe`, folder diffs, the request log."""
import getpass
import hashlib
import json
import os
import queue
import subprocess
import threading
import time

STAND = os.environ["STAND"]
WORK = os.environ["WORK"]
USER = getpass.getuser()
PATH = os.environ["PATH"]


def inside(env, argv):
    """argv as the runner's user inside the namespace, with exactly this environment."""
    return ["sudo", "ip", "netns", "exec", "probe", "sudo", "-u", USER, "env", "-i",
            *[f"{name}={value}" for name, value in env.items()], *argv]


def mode(**values):
    with open(os.path.join(STAND, "mode.json"), "w") as file:
        json.dump(values, file)


def clear_seen():
    open(os.path.join(STAND, "seen.jsonl"), "w").close()


def seen():
    with open(os.path.join(STAND, "seen.jsonl")) as file:
        return [json.loads(line) for line in file]


def requests(start=0.0):
    """The requests since the last clear, as short lines with their time after `start`."""
    lines = []
    for entry in seen():
        at = f"+{entry['t'] - start:5.1f}s " if start else ""
        rest = {name: value for name, value in entry.items() if name != "t" and value is not None}
        lines.append(at + json.dumps(rest))
    return lines


def snapshot(*roots):
    files = {}
    for root in roots:
        for folder, folders, names in os.walk(root):
            for name in folders:
                files[os.path.join(folder, name) + "/"] = "dir"
            for name in names:
                path = os.path.join(folder, name)
                try:
                    with open(path, "rb") as file:
                        files[path] = hashlib.sha256(file.read()).hexdigest()[:10]
                except OSError as error:
                    files[path] = f"unreadable {error.errno}"
    return files


def diff(before, after, base):
    short = lambda path: path.replace(base + "/", "")
    return {
        "added": sorted(short(path) for path in after.keys() - before.keys()),
        "changed": sorted(short(p) for p in after.keys() & before.keys() if after[p] != before[p]),
        "removed": sorted(short(path) for path in before.keys() - after.keys()),
    }


def converse(argv, cwd, frames, ids, hold=0.0, limit=75.0):
    """Writes the frames, waits for a control_response of each id, holds the input open for
    `hold` seconds and closes it. Times are seconds from the start."""
    start = time.time()
    child = subprocess.Popen(argv, cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE)
    lines, errors = queue.Queue(), []

    def read():
        for line in child.stdout:
            lines.put(line)
        lines.put(None)

    threading.Thread(target=read, daemon=True).start()
    drain = threading.Thread(target=lambda: errors.append(child.stderr.read()), daemon=True)
    drain.start()
    try:
        for frame in frames:
            child.stdin.write((json.dumps(frame) + "\n").encode())
        child.stdin.flush()
    except OSError:
        pass
    answers, events, waiting = {}, [], set(ids)
    while waiting and time.time() - start < limit:
        try:
            line = lines.get(timeout=0.2)
        except queue.Empty:
            continue
        if line is None:
            break
        try:
            event = json.loads(line)
        except ValueError:
            events.append({"not_json": line[:200].decode("utf-8", "replace")})
            continue
        if event.get("type") == "control_response":
            response = event["response"]
            answers[response.get("request_id")] = (round(time.time() - start, 2), response)
            waiting.discard(response.get("request_id"))
        else:
            events.append({"type": event.get("type"), "subtype": event.get("subtype")})
    if hold:
        time.sleep(hold)
    closed = round(time.time() - start, 2)
    try:
        child.stdin.close()
    except OSError:
        pass
    try:
        code = child.wait(timeout=100)
    except subprocess.TimeoutExpired:
        subprocess.run(["sudo", "pkill", "-KILL", "-P", str(child.pid)])
        child.kill()
        code = "did not end in 100 s"
    drain.join(timeout=5)
    return {
        "answers": answers,
        "events": events,
        "stdin_closed_at": closed,
        "ended_at": round(time.time() - start, 2),
        "code": code,
        "stderr": (errors[0] if errors else b"")[-600:].decode("utf-8", "replace"),
        "start": start,
    }


def run(argv, cwd, limit=90.0):
    """One command with no input and no terminal."""
    start = time.time()
    try:
        done = subprocess.run(argv, cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True,
                              timeout=limit, start_new_session=True)
        code, out, err = done.returncode, done.stdout, done.stderr
    except subprocess.TimeoutExpired as expired:
        code, out, err = f"timeout {limit}s", expired.stdout or b"", expired.stderr or b""
    return {"code": code, "s": round(time.time() - start, 2),
            "stdout": out.decode("utf-8", "replace"), "stderr": err[-1500:].decode("utf-8", "replace")}


def head(title):
    print(f"\n######## {title}", flush=True)


def show(name, value):
    print(f"--- {name}: {json.dumps(value, ensure_ascii=False)}", flush=True)
