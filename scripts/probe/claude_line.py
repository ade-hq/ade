"""A real Claude Code in an empty home, without sign-in: what stays in its input line.

A fake model on localhost answers, the API key is a made-up word, nothing is spent.
"""
import fcntl, http.server, json, os, pty, select, struct, sys, tempfile, termios, threading, time
from pathlib import Path

import pyte

CLAUDE = sys.argv[1]
KEY = "made-up-word"
EVENTS = ["SessionStart", "UserPromptSubmit", "PreToolUse", "PermissionRequest", "Notification",
          "PostToolUse", "PostToolUseFailure", "Stop", "StopFailure", "SessionEnd", "Interrupt"]
START = time.monotonic()
tools_used = 0


def now():
    return round(time.monotonic() - START, 2)


def say(*words):
    print(*words, flush=True)


def words_of(message):
    content = message.get("content")
    if isinstance(content, str):
        return content
    return "\n".join(block.get("text", "") for block in content or [] if block.get("type") == "text")


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, code, kind, body):
        self.send_response(code)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_HEAD(self):
        self.reply(200, "text/plain", b"")

    def do_GET(self):
        self.reply(404, "application/json", b"{}")

    def do_POST(self):
        global tools_used
        request = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
        if "count_tokens" in self.path:
            return self.reply(200, "application/json", b'{"input_tokens": 1}')
        messages = request.get("messages") or [{}]
        last = messages[-1]
        asked = words_of(last)
        result = isinstance(last.get("content"), list) and any(
            block.get("type") == "tool_result" for block in last["content"])
        main = len(request.get("tools", [])) > 1
        say(f"model: at {now()}, main: {main}, tool result: {result}, "
            f"queued words in it: {'queued words' in asked}")
        slow, name, tool, text = 0, "", False, "ok"
        if main and result:
            text = f"TOOL-DONE-{tools_used}"
        elif main and "Say hello" in asked:
            slow, name, text = 8, "first", ""
        elif main and "my begun line" in asked:
            slow, name, tool, text = 5, "second", True, ""
        elif main and "run the tool" in asked:
            tool, text = True, "Running."
        if not request.get("stream"):
            return self.reply(200, "application/json", json.dumps({
                "id": "msg_probe", "type": "message", "role": "assistant", "model": request.get("model"),
                "content": [{"type": "text", "text": "ok"}], "stop_reason": "end_turn",
                "stop_sequence": None, "usage": {"input_tokens": 1, "output_tokens": 1}}).encode())
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()

        def send(event):
            self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())
            self.wfile.flush()

        usage = {"input_tokens": 1, "output_tokens": 1}
        send({"type": "message_start", "message": {
            "id": f"msg_{time.monotonic_ns()}", "type": "message", "role": "assistant", "content": [],
            "model": request.get("model"), "stop_reason": None, "stop_sequence": None, "usage": usage}})
        send({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})
        for number in range(slow):
            send({"type": "content_block_delta", "index": 0,
                  "delta": {"type": "text_delta", "text": f"{name}-word-{number}\n\n"}})
            time.sleep(1)
        if text:
            send({"type": "content_block_delta", "index": 0,
                  "delta": {"type": "text_delta", "text": text}})
        send({"type": "content_block_stop", "index": 0})
        if tool:
            tools_used += 1
            command = {"command": f"sleep 9 && touch paper-boat-{tools_used}.txt",
                       "description": "Create an empty file after a while"}
            send({"type": "content_block_start", "index": 1, "content_block": {
                "type": "tool_use", "id": f"toolu_probe{tools_used}", "name": "Bash", "input": {}}})
            send({"type": "content_block_delta", "index": 1,
                  "delta": {"type": "input_json_delta", "partial_json": json.dumps(command)}})
            send({"type": "content_block_stop", "index": 1})
        send({"type": "message_delta", "usage": usage,
              "delta": {"stop_reason": "tool_use" if tool else "end_turn", "stop_sequence": None}})
        send({"type": "message_stop"})


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=server.serve_forever, daemon=True).start()

root = Path(tempfile.mkdtemp(prefix="line-trial-")).resolve()
home, work, log = root / "home", root / "work", root / "events.jsonl"
home.mkdir()
work.mkdir()
log.touch()
# The first-run questions, answered beforehand: theme, the made-up key, folder trust.
(home / ".claude.json").write_text(json.dumps({
    "hasCompletedOnboarding": True, "theme": "dark",
    "customApiKeyResponses": {"approved": [KEY[-20:]], "rejected": []},
    "projects": {str(work): {"hasTrustDialogAccepted": True}}}))
hook = root / "hook"
hook.write_text(f"""#!{sys.executable}
import json, sys, time
event, data = sys.argv[1], json.load(sys.stdin)
with open({str(log)!r}, "a") as out:
    out.write(json.dumps({{"at": time.monotonic() - {START!r}, "event": event, "input": data}}) + "\\n")
""")
hook.chmod(0o755)
(root / "settings.json").write_text(json.dumps({"hooks": {
    event: [{"hooks": [{"type": "command", "command": f"'{hook}' {event}"}]}] for event in EVENTS}}))

env = {"HOME": str(home), "PATH": os.environ["PATH"], "TERM": "xterm-256color", "LANG": "C.UTF-8",
       "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{server.server_port}", "ANTHROPIC_API_KEY": KEY,
       "DISABLE_AUTOUPDATER": "1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1"}
pid, fd = pty.fork()
if pid == 0:
    os.chdir(work)
    os.execve(CLAUDE, [CLAUDE, "--settings", str(root / "settings.json"),
                       "--permission-mode", "default"], env)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
screen = pyte.Screen(120, 40)
stream = pyte.ByteStream(screen)


def pump(seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if not select.select([fd], [], [], 0.05)[0]:
            continue
        try:
            data = os.read(fd, 65536)
        except OSError:
            return False
        if not data:
            return False
        # What a terminal answers when it is asked for its cursor and kind.
        if b"\x1b[6n" in data:
            os.write(fd, b"\x1b[1;1R")
        if b"\x1b[c" in data:
            os.write(fd, b"\x1b[?62;22c")
        stream.feed(data)
    return True


def text():
    return "\n".join(line.rstrip() for line in screen.display if line.strip())


def until(word, seconds):
    end = time.monotonic() + seconds
    while word not in text() and time.monotonic() < end:
        if not pump(0.1):
            break
    say(f"on screen: {word!r}: {word in text()} at {now()}")


def stops():
    return sum(json.loads(line)["event"] == "Stop" for line in log.read_text().splitlines())


def until_stop(count, seconds):
    end = time.monotonic() + seconds
    while stops() < count and time.monotonic() < end:
        pump(0.1)
    say(f"Stop reports: {stops()}, waited for {count}, at {now()}")


def show(title):
    say(f"--- screen: {title} (at {now()} s)\n{text()}\n---")


def keys(name, data):
    say(f"keys: {name} {data!r} at {now()}")
    os.write(fd, data)


def types(words):
    say(f"types: {words!r} from {now()}")
    for letter in words:
        os.write(fd, letter.encode())
        pump(0.03)


ENTER = b"\r"
pump(8)
show("start")

say("=== 1. A line begun while the person's own turn runs, and left at its Stop")
types("Say hello")
keys("Enter", ENTER)
until("first-word-2", 30)
types("my begun line")
show("typed while the model answers")
until_stop(1, 30)
pump(3)
show("3 s after Stop")
pump(75)
show("78 s after Stop")

say("=== 2. A line begun before a permission dialog, the answer, and more of the line")
keys("Enter", ENTER)
until("second-word-2", 30)
types("second ")
until("Do you want to proceed", 30)
pump(1)
show("the dialog over the begun line")
keys("answer Yes", b"1")
pump(2)
show("the command runs")
types("third")
until_stop(2, 40)
pump(2)
show("after the turn with the dialog")
keys("Enter", ENTER)
until_stop(3, 20)
pump(2)

say("=== 3. A message queued while a tool runs, and a line begun after it")
types("run the tool")
keys("Enter", ENTER)
until("Do you want to proceed", 30)
pump(1)
keys("answer Yes", b"1")
pump(2)
types("queued words")
keys("Enter", ENTER)
pump(1)
types("after the queue")
show("queued, and a line begun")
until_stop(4, 40)
pump(6)
show("after the turn with the queue")
seen = stops()
keys("Enter", ENTER)
until_stop(seen + 1, 20)
pump(2)

say("=== 4. Line breaks inside one line")
seen = stops()
for name, data in [("a", b"a1"), ("Escape Enter", b"\x1b\r"), ("b and backslash", b"b2\\"),
                   ("Enter", ENTER), ("c", b"c3"), ("Ctrl+J", b"\n"), ("d", b"d4"),
                   ("paste", b"\x1b[200~e5\rf6\x1b[201~")]:
    keys(name, data)
    pump(1)
    say("prompts sent by it:", stops() - seen)
show("the line with its breaks")
keys("Enter", ENTER)
until_stop(seen + 1, 20)
pump(2)
show("the end")

for _ in range(3):
    try:
        os.write(fd, b"\x03")
    except OSError:
        break
    if not pump(0.6):
        break
pump(2)
try:
    os.kill(pid, 9)
except ProcessLookupError:
    pass
os.waitpid(pid, 0)
say("=== hook events, in order")
KEEP = ("prompt", "tool_name", "tool_input", "notification_type", "message", "reason", "source",
        "stop_hook_active", "last_assistant_message")
for record in sorted(map(json.loads, log.read_text().splitlines()), key=lambda r: r["at"]):
    say(f"{record['at']:.2f} {record['event']} "
        f"{json.dumps({key: record['input'][key] for key in KEEP if key in record['input']})}")
