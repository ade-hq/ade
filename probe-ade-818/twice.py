"""A model that only the service names: whether a later ask of the same run has it, and whether
an ask behind the limits question has it. The client alone, not through the core."""
import json
import queue
import subprocess
import threading
import time

from claude import LIST, MAIN, USAGE, Folder, install
from common import clear_seen, head, inside, mode, show
from claude import ARGS

AGAIN = {"type": "control_request", "request_id": "again", "request": {"subtype": "list_models"}}


def steps(folder, binary, script):
    """script: frames to write, a number to wait that many seconds, a string to wait for the
    answer of that id."""
    start = time.time()
    child = subprocess.Popen(inside(folder.env(), [binary, *ARGS]), cwd=folder.cwd, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    lines = queue.Queue()
    threading.Thread(target=lambda: [lines.put(line) for line in child.stdout], daemon=True).start()
    got = {}
    for step in script:
        if isinstance(step, dict):
            child.stdin.write((json.dumps(step) + "\n").encode())
            child.stdin.flush()
        elif isinstance(step, (int, float)):
            time.sleep(step)
        else:
            while step not in got and time.time() - start < 60:
                try:
                    event = json.loads(lines.get(timeout=0.2))
                except (queue.Empty, ValueError):
                    continue
                if event.get("type") == "control_response":
                    response = event["response"]
                    values = [m.get("value") for m in (response.get("response") or {}).get("models") or []]
                    got[response["request_id"]] = (round(time.time() - start, 2),
                                                   "has extra" if "claude-probe-extra" in values else "without",
                                                   len(values))
    child.stdin.close()
    child.wait(timeout=60)
    return got


def main():
    mode()
    binary = install(MAIN)
    for delay in (0, 1):
        for title, script in (
            ("list, 3 s, list again in the same run", [LIST, "list", 3, AGAIN, "again"]),
            ("usage and list written together", [USAGE, LIST, "usage", "list"]),
            ("list written after the usage answer", [USAGE, "usage", LIST, "list"]),
        ):
            head(f"service replies after {delay} s: {title}")
            mode(extra=True, extra_delay=delay)
            folder = Folder(f"max-t{delay}{len(script)}{script[0]['request_id']}{'x' if 'list' == script[1] else ''}"
                            f"{abs(hash(title)) % 997}")
            clear_seen()
            show("this run", steps(folder, binary, script))
            show("the next run", steps(folder, binary, [LIST, "list"]))
    mode()


main()
