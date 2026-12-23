"""A real Claude Code whose provider is overloaded: what its records say.

A stand-in on localhost answers the first turn and refuses the second, until the client's own
retries run out. The sign-in is a made-up word, nothing is spent. Every case has its own home,
and the cases run side by side because the retries take minutes.
"""
import fcntl, http.server, json, os, pty, select, struct, subprocess, sys, tempfile, termios
import threading, time
from pathlib import Path

CLAUDE = sys.argv[1]
WORD = "made-up-word"
WAIT = 600
CASES = [f"{mode}-{failure}-{login}-{model}" for mode in ("terminal", "dialogue")
         for failure, login, model in [("529", "key", "sonnet"), ("529", "key", "opus"),
                                       ("529", "token", "sonnet"), ("529", "token", "opus"),
                                       ("500", "token", "sonnet"), ("refused", "token", "sonnet")]]

if len(sys.argv) == 2:
    children, deadline = [], time.monotonic() + 740
    for case in CASES:
        out = tempfile.TemporaryFile("w+")
        children.append((case, out, subprocess.Popen(
            [sys.executable, "-u", __file__, CLAUDE, case], stdout=out, stderr=out,
            stdin=subprocess.DEVNULL)))
        time.sleep(1)
    for case, out, child in children:
        try:
            child.wait(max(1, deadline - time.monotonic()))
        except subprocess.TimeoutExpired:
            child.kill()
        out.seek(0)
        print(f"=== CASE {case} exit {child.poll()}\n{out.read()}", flush=True)
    sys.exit(0)

CASE = sys.argv[2]
MODE, FAILURE, LOGIN, MODEL = CASE.split("-")
START = time.monotonic()
failing = threading.Event()
lock = threading.Lock()
SESSION = f"00000000-0000-4000-8000-{CASES.index(CASE) + 1:012d}"
root = Path(tempfile.mkdtemp(prefix="overload-")).resolve()
home, work, log = root / "home", root / "work", root / "events.jsonl"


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
        model, stream = request.get("model"), bool(request.get("stream"))
        say("REQUEST", json.dumps({"at": now(), "model": model, "stream": stream,
                                   "tools": len(request.get("tools") or []),
                                   "effort": (request.get("output_config") or {}).get("effort"),
                                   "answer": FAILURE if failing.is_set() else "200"}))
        if failing.is_set():
            kind, words = (("overloaded_error", "Overloaded") if FAILURE == "529"
                           else ("api_error", "Internal server error"))
            return self.reply(int(FAILURE), json.dumps({
                "type": "error", "error": {"type": kind, "message": words},
                "request_id": "req_recording"}).encode(),
                x_should_retry="true", request_id="req_recording")
        usage = {"input_tokens": 1, "output_tokens": 1}
        message = {"id": f"msg_{time.monotonic_ns()}", "type": "message", "role": "assistant",
                   "model": model, "stop_sequence": None, "usage": usage}
        if not stream:
            return self.reply(200, json.dumps({**message, "stop_reason": "end_turn", "content": [
                {"type": "text", "text": "ok"}]}).encode())
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for event in [
            {"type": "message_start", "message": {**message, "content": [], "stop_reason": None}},
            {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}},
            {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "ok"}},
            {"type": "content_block_stop", "index": 0},
            {"type": "message_delta", "usage": usage,
             "delta": {"stop_reason": "end_turn", "stop_sequence": None}},
            {"type": "message_stop"},
        ]:
            self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())
        self.wfile.flush()


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=server.serve_forever, daemon=True).start()


def break_provider():
    say("the provider fails from", now())
    failing.set()
    if FAILURE == "refused":
        server.shutdown()
        server.server_close()


home.mkdir()
work.mkdir()
log.touch()
# The first-run questions, answered beforehand: theme, the made-up key, folder trust.
(home / ".claude.json").write_text(json.dumps({
    "hasCompletedOnboarding": True, "theme": "dark",
    "customApiKeyResponses": {"approved": [WORD[-20:]], "rejected": []},
    "projects": {str(work): {"hasTrustDialogAccepted": True}}}))
hook = root / "hook"
hook.write_text(f"""#!{sys.executable}
import json, sys, time
event, data = sys.argv[1], json.load(sys.stdin)
with open({str(log)!r}, "a") as out:
    out.write(json.dumps({{"at": round(time.monotonic() - {START!r}, 2), "event": event, "input": data}}) + "\\n")
if event == "status_line":
    print("status")
""")
hook.chmod(0o755)
EVENTS = ["SessionStart", "UserPromptSubmit", "Notification", "Stop", "StopFailure", "SessionEnd"]
settings = root / "settings.json"
settings.write_text(json.dumps({
    "statusLine": {"type": "command", "command": f"'{hook}' status_line"},
    "hooks": {event: [{"hooks": [{"type": "command", "command": f"'{hook}' {event}"}]}]
              for event in EVENTS}}))
env = {"HOME": str(home), "PATH": os.environ["PATH"], "TERM": "xterm-256color", "LANG": "C.UTF-8",
       "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{server.server_port}",
       "DISABLE_AUTOUPDATER": "1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
       "CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS": "1",
       ("ANTHROPIC_API_KEY" if LOGIN == "key" else "CLAUDE_CODE_OAUTH_TOKEN"): WORD}
COMMON = ["--session-id", SESSION, "--model", MODEL, "--effort", "high", "--settings", str(settings)]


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


def terminal():
    import pyte
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(work)
        os.execve(CLAUDE, [CLAUDE, *COMMON, "--permission-mode", "default"], env)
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
            # What a terminal answers when it is asked for its cursor and kind.
            if b"\x1b[6n" in data:
                os.write(fd, b"\x1b[1;1R")
            if b"\x1b[c" in data:
                os.write(fd, b"\x1b[?62;22c")
            try:
                stream.feed(data)
            except Exception as error:
                say("screen:", type(error).__name__)
        return done()

    def show(title):
        rows = "\n".join(row.rstrip() for row in screen.display if row.strip())
        say(f"--- screen: {title} (at {now()} s)\n{rows}\n---")

    def send(words, count):
        for letter in words:
            os.write(fd, letter.encode())
            pump(0.03)
        for _ in range(3):
            os.write(fd, b"\r")
            if pump(8, lambda: len(events("UserPromptSubmit")) >= count):
                return
        show("the prompt was not taken")

    say("started:", pump(60, lambda: bool(events("SessionStart"))), now())
    pump(8)
    send("Say hello", 1)
    say("first turn ended:", pump(60, lambda: bool(events("Stop"))), now())
    pump(2)
    break_provider()
    send("Go on", 2)
    pump(20)
    show("while it retries")
    say("second turn ended:", pump(WAIT, lambda: bool(events("StopFailure"))), now())
    pump(5)
    show("after the failure")
    for _ in range(3):
        try:
            os.write(fd, b"\x03")
        except OSError:
            break
        pump(0.6)
    pump(2)
    try:
        os.kill(pid, 9)
    except ProcessLookupError:
        pass
    os.waitpid(pid, 0)


def dialogue():
    child = subprocess.Popen(
        [CLAUDE, *COMMON, "--print", "--input-format", "stream-json", "--output-format",
         "stream-json", "--verbose", "--replay-user-messages", "--permission-prompt-tool", "stdio"],
        cwd=work, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        text=True)
    results = threading.Semaphore(0)

    def read():
        for line in child.stdout:
            try:
                frame = json.loads(line)
            except ValueError:
                say("OUTPUT", line.rstrip()[:300])
                continue
            if frame.get("subtype") == "init":
                frame = {key: frame.get(key) for key in (
                    "type", "subtype", "session_id", "model", "apiKeySource", "claude_code_version")}
            say("FRAME", json.dumps({"at": now(), "frame": frame}))
            if frame.get("type") == "result":
                results.release()

    reader = threading.Thread(target=read, daemon=True)
    reader.start()

    def send(words, number):
        child.stdin.write(json.dumps({
            "type": "user", "session_id": SESSION, "parent_tool_use_id": None,
            "uuid": f"00000000-0000-4000-9000-{number:012d}",
            "message": {"role": "user", "content": [{"type": "text", "text": words}]}}) + "\n")
        child.stdin.flush()

    send("Say hello", 1)
    say("first turn ended:", results.acquire(timeout=90), now())
    break_provider()
    send("Go on", 2)
    say("second turn ended:", results.acquire(timeout=WAIT), now())
    time.sleep(2)
    child.stdin.close()
    try:
        child.wait(20)
    except subprocess.TimeoutExpired:
        child.kill()
    reader.join(5)


try:
    terminal() if MODE == "terminal" else dialogue()
finally:
    last = None
    for record in events():
        if record["event"] == "status_line":
            seen = {key: record["input"].get(key) for key in ("model", "effort", "prompt_id")}
            if seen == last:
                continue
            last, record["input"] = seen, seen
        say("HOOK", json.dumps(record))
    for path in sorted((home / ".claude" / "projects").rglob("*.jsonl")):
        say("transcript", path.name)
        for line in path.read_text().splitlines():
            row = json.loads(line)
            # Other rows carry the system prompt and the client's own bookkeeping.
            keep = row.get("type") in ("user", "assistant") or row.get("subtype") == "api_error"
            say("ROW", json.dumps(row if keep else {
                key: row[key] for key in ("type", "subtype") if key in row}))
