"""A real Claude Code at rest: does it send `idle_prompt` while a background command is open?

A stand-in on localhost plays the model: it answers "ok" and starts a command in the background
when the scene asks for one. The sign-in is a made-up word, nothing is spent. Every scene has its
own home, the scenes run side by side, and nothing is typed after the prompt.
"""
import fcntl, http.server, json, os, pty, select, signal, struct, subprocess, sys, tempfile
import termios, threading, time
from pathlib import Path

CLAUDE = sys.argv[1]
WORD = "made-up-word"
WATCH = 150
SCENES = ["0-nothing", "1-wait", "2-shell", "3-wait-letter",
          "4-limit", "5-limit-wait", "6-limit-wait-continue", "7-limit-wait-letter",
          # A person closes the menu, or ends the automatic wait, with one key.
          "8-limit-esc", "9-limit-wait-esc", "10-limit-row1", "11-limit-wait-row1",
          "12-limit-continue-esc", "13-limit-wait-continue-esc",
          "14-limit-wait-continue-letter", "15-limit-esc-late"]

if len(sys.argv) == 2:
    children, results, deadline = [], [], time.monotonic() + 740
    for scene in SCENES[8:]:  # 0 to 7 were recorded by the runs before this one
        out = tempfile.TemporaryFile("w+")
        children.append((scene, out, subprocess.Popen(
            [sys.executable, "-u", __file__, CLAUDE, scene], stdout=out, stderr=out,
            stdin=subprocess.DEVNULL)))
        time.sleep(1)
    for scene, out, child in children:
        try:
            child.wait(max(1, deadline - time.monotonic()))
        except subprocess.TimeoutExpired:
            child.kill()
        out.seek(0)
        text = out.read()
        results += [line for line in text.splitlines() if line.startswith("RESULT")]
        print(f"=== SCENE {scene} exit {child.poll()}\n{text}", flush=True)
    print("=== RESULTS", *results, sep="\n", flush=True)
    # Red: the client did not take the refusal for a plan limit, or the control has no notice.
    sys.exit(max(abs(child.poll() or 0) for _, _, child in children))

SCENE = sys.argv[2]
START = time.monotonic()
lock = threading.Lock()
SESSION = f"00000000-0000-4000-8000-{SCENES.index(SCENE) + 1:012d}"
WAITS, LIMIT, LETTER = "wait" in SCENE, "limit" in SCENE, "letter" in SCENE
KEY = b"\x1b" if "esc" in SCENE else b"\r" if "row1" in SCENE else None
pressed = None
limited = threading.Event()
RESET = int(time.time()) + 3 * 3600
COMMAND = "ade event wait"
# The words of ADE's own hook at a `Stop` without an open wait.
REQUEST = ("You have no open wait, so you will not hear your messages. "
           f"Start it now in the background: {COMMAND}")
root = Path(tempfile.mkdtemp(prefix="idle-")).resolve()
home, work, log, letter = root / "home", root / "work", root / "events.jsonl", root / "letter"


def say(*words):
    line = " ".join(map(str, words)).replace(str(work), "/work/recording").replace(str(root), "/work")
    with lock:
        print(line, flush=True)


def plan(status):
    """What the service says about a subscription's windows, in the scenes at the limit."""
    said = {"status": status, "reset": RESET, "representative-claim": "five_hour",
            "5h-status": status, "5h-reset": RESET,
            "5h-utilization": "1.0" if status == "rejected" else "0.5",
            "7d-status": "allowed", "7d-reset": RESET + 5 * 86400, "7d-utilization": "0.3",
            "fallback-percentage": "0.5", "overage-status": "rejected",
            "overage-disabled-reason": "org_level_disabled"}
    return {f"anthropic-ratelimit-unified-{key}": str(value) for key, value in said.items()} if LIMIT else {}


def now():
    return round(time.monotonic() - START, 2)


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, code, body, **headers):
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        for key, value in headers.items():
            self.send_header(key.replace("_", "-"), value)
        self.end_headers()
        self.wfile.write(body)

    def do_HEAD(self):
        self.reply(200, b"")

    def do_GET(self):
        self.reply(404, b"{}")

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
        if "/v1/messages" not in self.path:
            return self.reply(404, b"{}")
        if "count_tokens" in self.path:
            return self.reply(200, b'{"input_tokens": 1}')
        # What came after the model's last answer decides the next one.
        messages, tools = request.get("messages") or [], request.get("tools") or []
        answers = [at for at, one in enumerate(messages) if one.get("role") == "assistant"]
        news = json.dumps(messages[answers[-1] + 1 if answers else 0:])
        command = None
        if tools and "tool_result" not in news:
            if REQUEST in news:
                command = COMMAND
            elif SCENE == "2-shell" and "Say hello" in news:
                command = "sleep 300"
        model, stream = request.get("model"), bool(request.get("stream"))
        say("REQUEST", json.dumps({"at": now(), "model": model, "stream": stream,
                                   "tools": len(tools), "messages": len(messages),
                                   "answer": "429" if limited.is_set() else command or "ok",
                                   "news": news[-240:]}))
        if limited.is_set():
            return self.reply(429, json.dumps({
                "type": "error", "error": {"type": "rate_limit_error", "message":
                    "This request would exceed your account's rate limit. Please try again later."},
                "request_id": "req_recording"}).encode(), **plan("rejected"),
                retry_after=str(RESET - int(time.time())), request_id="req_recording")
        usage = {"input_tokens": 1, "output_tokens": 1}
        stop = "tool_use" if command else "end_turn"
        call = {"command": command, "description": "Background command", "run_in_background": True}
        block = ({"type": "tool_use", "id": f"toolu_{time.monotonic_ns()}", "name": "Bash"}
                 if command else {"type": "text"})
        message = {"id": f"msg_{time.monotonic_ns()}", "type": "message", "role": "assistant",
                   "model": model, "stop_sequence": None, "usage": usage}
        if not stream:
            return self.reply(200, json.dumps({**message, "stop_reason": stop, "content": [
                {**block, **({"input": call} if command else {"text": "ok"})}]}).encode(),
                **plan("allowed"))
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        for key, value in plan("allowed").items():
            self.send_header(key, value)
        self.end_headers()
        for event in [
            {"type": "message_start", "message": {**message, "content": [], "stop_reason": None}},
            {"type": "content_block_start", "index": 0,
             "content_block": {**block, **({"input": {}} if command else {"text": ""})}},
            {"type": "content_block_delta", "index": 0, "delta": (
                {"type": "input_json_delta", "partial_json": json.dumps(call)} if command
                else {"type": "text_delta", "text": "ok"})},
            {"type": "content_block_stop", "index": 0},
            {"type": "message_delta", "usage": usage,
             "delta": {"stop_reason": stop, "stop_sequence": None}},
            {"type": "message_stop"},
        ]:
            self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())
        self.wfile.flush()


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=server.serve_forever, daemon=True).start()

home.mkdir()
work.mkdir()
(root / "bin").mkdir()
log.touch()
# The first-run questions, answered beforehand: theme and folder trust.
(home / ".claude.json").write_text(json.dumps({
    "hasCompletedOnboarding": True, "theme": "dark",
    "projects": {str(work): {"hasTrustDialogAccepted": True}}}))
if LIMIT:
    # The client waits for a reset only with a saved sign-in. This one is made up too.
    (home / ".claude").mkdir()
    (home / ".claude" / ".credentials.json").write_text(json.dumps({"claudeAiOauth": {
        "accessToken": WORD, "refreshToken": WORD, "expiresAt": (RESET + 86400) * 1000,
        "scopes": ["user:inference", "user:profile"], "subscriptionType": "max",
        "rateLimitTier": "default_claude_max_5x"}}))
    (home / ".claude" / ".credentials.json").chmod(0o600)
for name in (".bashrc", ".bash_profile"):
    (home / name).write_text(f"export PATH='{root / 'bin'}':\"$PATH\"\n")
NOTE = f"""#!{sys.executable}
import json, os, sys, time
def note(event, **more):
    with open({str(log)!r}, "a") as out:
        out.write(json.dumps({{"at": round(time.monotonic() - {START!r}, 2), "event": event, **more}}) + "\\n")
"""
hook = root / "hook"
# As ADE's hook: a `Stop` that names no open wait is answered once in a turn with the request.
hook.write_text(NOTE + f"""
event, data = sys.argv[1], json.load(sys.stdin)
open_wait = any(task.get("command") == {COMMAND!r} for task in data.get("background_tasks") or [])
asks = {WAITS!r} and event == "Stop" and not open_wait and not data.get("stop_hook_active")
note(event, asks=asks, input=data)
if asks:
    print(json.dumps({{"hookSpecificOutput": {{"hookEventName": "Stop", "additionalContext": {REQUEST!r}}}}}))
if event == "status_line":
    print("status")
""")
# The stand-in for `ade event wait`: it ends when a letter comes.
wait = root / "bin" / "ade"
wait.write_text(NOTE + f"""
note("wait opened", input=sys.argv[1:])
end = time.monotonic() + 700
while not os.path.exists({str(letter)!r}) and time.monotonic() < end:
    time.sleep(0.1)
if os.path.exists({str(letter)!r}):
    os.remove({str(letter)!r})
note("wait ended", input=[])
print("a letter")
""")
hook.chmod(0o755)
wait.chmod(0o755)
EVENTS = ["SessionStart", "UserPromptSubmit", "PermissionRequest", "PostToolUse", "Notification",
          "Stop", "StopFailure", "SessionEnd"]
settings = root / "settings.json"
settings.write_text(json.dumps({
    **({"autoContinueAtUsageLimit": False} if LIMIT and "continue" not in SCENE else {}),
    "statusLine": {"type": "command", "command": f"'{hook}' status_line"},
    "hooks": {event: [{"hooks": [{"type": "command", "command": f"'{hook}' {event}"}]}]
              for event in EVENTS}}))
env = {"HOME": str(home), "PATH": f"{root / 'bin'}:{os.environ['PATH']}", "SHELL": "/bin/bash",
       "TERM": "xterm-256color", "LANG": "C.UTF-8",
       "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{server.server_port}",
       "DISABLE_AUTOUPDATER": "1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
       **({} if LIMIT else {"CLAUDE_CODE_OAUTH_TOKEN": WORD})}
ARGS = ["--session-id", SESSION, "--model", "sonnet", "--effort", "high", "--settings",
        str(settings), "--permission-mode", "default", "--allowedTools", "Bash"]


def events(*names):
    found = []
    for line in log.read_text().splitlines():
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if not names or record["event"] in names:
            found.append(record)
    return found


def ends():
    """The ends of turns. A `Stop` that the hook answered with the request is none."""
    return [one for one in events("Stop", "StopFailure") if not one["asks"]]


def notices(after=0):
    return [one for one in events("Notification")
            if one["at"] > after and one["input"].get("notification_type") == "idle_prompt"]


def terminal():
    global pressed
    import pyte
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(work)
        os.execve(CLAUDE, [CLAUDE, *ARGS], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
    screen = pyte.Screen(120, 40)
    stream = pyte.ByteStream(screen)

    def pump(seconds, done=lambda: False):
        end, look = time.monotonic() + seconds, 0
        while time.monotonic() < end:
            if time.monotonic() > look:
                if done():
                    return True
                look = time.monotonic() + 0.3
            if not select.select([fd], [], [], 0.05)[0]:
                continue
            try:
                data = os.read(fd, 65536)
            except OSError:
                return done()
            if not data:
                return done()
            # What a terminal answers when it is asked for its cursor and kind. The time is
            # printed: the client could take an answer for typing.
            for asked, answer in ((b"\x1b[6n", b"\x1b[1;1R"), (b"\x1b[c", b"\x1b[?62;22c")):
                if asked in data:
                    os.write(fd, answer)
                    say("TERMINAL answered", asked, now())
            try:
                stream.feed(data)
            except Exception as error:
                say("screen:", type(error).__name__)
        return done()

    def show(title):
        rows = "\n".join(row.rstrip() for row in screen.display if row.strip())
        say(f"--- screen: {title} (at {now()} s)\n{rows}\n---")

    def send(words, count):
        for one in words:
            os.write(fd, one.encode())
            pump(0.03)
        for _ in range(3):
            os.write(fd, b"\r")
            say("TYPED enter", now())
            if pump(8, lambda: len(events("UserPromptSubmit")) >= count):
                return
        show("the prompt was not taken")

    say("started:", pump(60, lambda: bool(events("SessionStart"))), now())
    pump(8)
    send("Say hello", 1)
    say("turn ended:", pump(60, lambda: bool(ends())), now())
    if LIMIT:
        pump(2)
        limited.set()
        say("LIMIT", now())
        send("Go on", len(events("UserPromptSubmit")) + 1)
        say("turn at the limit ended:", pump(200, lambda: bool(events("StopFailure"))), now())
    if LETTER and ends():
        count, first = len(ends()), ends()[-1]["at"]
        say("notice before the letter:", pump(100, lambda: bool(notices(first))), now())
        pump(2)
        show("before the letter")
        letter.write_text("a letter")
        say("LETTER", now())
        say("turn after the letter ended:", pump(60, lambda: len(ends()) > count), now())
    if KEY and ends():
        words = "Continuing automatically" if "continue" in SCENE else "What do you want to do?"
        say("RESULT", SCENE + ": the client shows", repr(words) + ":",
            pump(15, lambda: any(words in row for row in screen.display)), now())
        # The late key comes when the 60 s of the notice are over.
        pump(90 if "late" in SCENE else 5)
        show("before the key")
        os.write(fd, KEY)
        pressed = now()
        say("KEY", KEY, pressed)
    pump(5)
    show("5 s after the key" if KEY else "5 s after the end of the turn")
    pump(WATCH - 5)
    show("at the end")
    finish = now()
    say("FINISH", finish)
    for number in (signal.SIGTERM, signal.SIGKILL):
        try:
            os.kill(pid, number)
        except ProcessLookupError:
            break
        pump(3)
    os.waitpid(pid, 0)
    return finish


finish = None
try:
    finish = terminal()
finally:
    finish, last = finish or now(), {}
    for record in events():
        if record["event"] == "status_line":
            # Every field once, then only what changed. The running cost changes every time.
            seen = {key: value for key, value in record["input"].items() if key != "cost"}
            changed = {key: seen.get(key) for key in {**last, **seen} if seen.get(key) != last.get(key)}
            if not changed:
                continue
            last, record["input"] = seen, {**changed, "cost": record["input"].get("cost")}
        say("HOOK", json.dumps(record))
    for path in sorted((home / ".claude" / "projects").rglob("*.jsonl")):
        say("transcript", path.name)
        for line in path.read_text().splitlines():
            row = json.loads(line)
            # Other rows carry the system prompt and the client's own bookkeeping.
            keep = row.get("type") in ("user", "assistant") or row.get("subtype") == "api_error"
            say("ROW", json.dumps(row if keep else {
                key: row[key] for key in ("type", "subtype") if key in row}))
    turns = ends()
    if not turns:
        say(f"RESULT {SCENE}: no turn ended")
    for number, end in enumerate(turns):
        # The watch of a turn's end is over when the next prompt comes, typed or not.
        until = min([one["at"] for one in events("UserPromptSubmit") if one["at"] > end["at"]]
                    + [finish])
        came = [one["at"] for one in notices(end["at"]) if one["at"] <= until]
        named = end["input"].get("background_tasks")
        named = named and [[task.get(key) for key in ("type", "status", "command")] for task in named]
        say(f"RESULT {SCENE}: turn {number + 1}, {end['event']}",
            *([end["input"].get("error")] if "error" in end["input"] else []), f"at {end['at']} s,",
            f"background_tasks {json.dumps(named)}:",
            "idle_prompt after " + ", ".join(f"{at - end['at']:.1f} s" for at in came) if came
            else f"no idle_prompt in {until - end['at']:.0f} s")
    if pressed:
        came = [f"{one['at'] - pressed:.1f} s" for one in notices(pressed)]
        say(f"RESULT {SCENE}: key {KEY} at {pressed} s, idle_prompt after the key:",
            ", ".join(came) or f"none in {finish - pressed:.0f} s")
    others = [[one["at"], one["input"].get("notification_type")] for one in events("Notification")]
    say(f"RESULT {SCENE}: all notices {json.dumps(others)}, last rate_limits",
        json.dumps(last.get("rate_limits")))

window = (last.get("rate_limits") or {}).get("five_hour") or {}
if LIMIT and not (window.get("used_percentage") == 100 and window.get("resets_at")):
    say(f"RESULT {SCENE}: limit: not recorded")
    sys.exit(1)
if SCENE == "0-nothing" and not notices():
    sys.exit(1)
