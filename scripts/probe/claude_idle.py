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
SCENES = ["0-nothing", "1-wait", "2-shell", "3-wait-again"]

if len(sys.argv) == 2:
    children, results, deadline = [], [], time.monotonic() + 740
    for scene in SCENES:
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
    # Without the notice in the control the run proves nothing.
    sys.exit(0 if any("0-nothing" in line and "idle_prompt after" in line for line in results) else 1)

SCENE = sys.argv[2]
START = time.monotonic()
lock = threading.Lock()
SESSION = f"00000000-0000-4000-8000-{SCENES.index(SCENE) + 1:012d}"
WAITS = "wait" in SCENE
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
                                   "answer": command or "ok", "news": news[-240:]}))
        usage = {"input_tokens": 1, "output_tokens": 1}
        stop = "tool_use" if command else "end_turn"
        call = {"command": command, "description": "Background command", "run_in_background": True}
        block = ({"type": "tool_use", "id": f"toolu_{time.monotonic_ns()}", "name": "Bash"}
                 if command else {"type": "text"})
        message = {"id": f"msg_{time.monotonic_ns()}", "type": "message", "role": "assistant",
                   "model": model, "stop_sequence": None, "usage": usage}
        if not stream:
            return self.reply(200, json.dumps({**message, "stop_reason": stop, "content": [
                {**block, **({"input": call} if command else {"text": "ok"})}]}).encode())
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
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
    "statusLine": {"type": "command", "command": f"'{hook}' status_line"},
    "hooks": {event: [{"hooks": [{"type": "command", "command": f"'{hook}' {event}"}]}]
              for event in EVENTS}}))
env = {"HOME": str(home), "PATH": f"{root / 'bin'}:{os.environ['PATH']}", "SHELL": "/bin/bash",
       "TERM": "xterm-256color", "LANG": "C.UTF-8",
       "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{server.server_port}",
       "DISABLE_AUTOUPDATER": "1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
       "CLAUDE_CODE_OAUTH_TOKEN": WORD}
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
    if SCENE == "3-wait-again" and ends():
        first = ends()[-1]["at"]
        say("notice before the letter:", pump(100, lambda: bool(notices(first))), now())
        pump(2)
        show("before the letter")
        letter.write_text("a letter")
        say("LETTER", now())
        say("turn after the letter ended:", pump(60, lambda: len(ends()) > 1), now())
    pump(5)
    show("5 s after the end of the turn")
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
            last, record["input"] = seen, changed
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
        named = [[task.get(key) for key in ("type", "status", "command")]
                 for task in end["input"].get("background_tasks") or []]
        say(f"RESULT {SCENE}: turn {number + 1}, {end['event']} at {end['at']} s,",
            f"background_tasks {json.dumps(named)}:",
            "idle_prompt after " + ", ".join(f"{at - end['at']:.1f} s" for at in came) if came
            else f"no idle_prompt in {until - end['at']:.0f} s")
