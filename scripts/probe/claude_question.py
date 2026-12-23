"""A real Claude Code in an empty home, without sign-in: what its question tool raises.

A fake model on localhost answers, the API key is a made-up word, nothing is spent.
"""
import fcntl, http.server, json, os, pty, re, select, struct, sys, tempfile, termios, threading, time
from pathlib import Path

import pyte

CLAUDE, CASE = sys.argv[1], sys.argv[2]
KEY = "made-up-word"
QUESTION = "Which colour should the paper boat be?"
INPUT = {"questions": [{"question": QUESTION, "header": "Colour", "multiSelect": False, "options": [
    {"label": "Teal", "description": "Blue and green"},
    {"label": "Amber", "description": "Warm yellow"}]}]}
BASH = CASE.startswith("bash")
TOOL = "Bash" if BASH else "AskUserQuestion"
TOOL_INPUT = {"command": "touch paper-boat.txt", "description": "Create an empty file"} if BASH else INPUT
EVENTS = ["SessionStart", "UserPromptSubmit", "PreToolUse", "PermissionRequest", "PermissionDenied",
          "Notification", "PostToolUse", "PostToolUseFailure", "PostToolBatch", "Elicitation",
          "Stop", "StopFailure", "SessionEnd", "Interrupt"]
START = time.monotonic()
asked = threading.Event()


def now():
    return round(time.monotonic() - START, 2)


def say(*words):
    print(*words, flush=True)


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, code, kind, body):
        self.send_response(code)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def slow(self, model):
        """A text answer of one word a second, to be interrupted."""
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        def send(event):
            self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())
            self.wfile.flush()
        try:
            send({"type": "message_start", "message": {
                "id": "msg_slow", "type": "message", "role": "assistant", "content": [], "model": model,
                "stop_reason": None, "stop_sequence": None,
                "usage": {"input_tokens": 1, "output_tokens": 1}}})
            send({"type": "content_block_start", "index": 0,
                  "content_block": {"type": "text", "text": ""}})
            for number in range(40):
                send({"type": "content_block_delta", "index": 0,
                      "delta": {"type": "text_delta", "text": f"slow-word-{number}\n\n"}})
                time.sleep(1)
            say(f"model: slow answer ran to its end at {now()}")
        except OSError:
            say(f"model: the client closed the slow answer at {now()}")

    def do_HEAD(self):
        self.reply(200, "text/plain", b"")

    def do_GET(self):
        say(f"model: GET {self.path} at {now()}")
        self.reply(404, "application/json", b"{}")

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
        if "count_tokens" in self.path:
            return self.reply(200, "application/json", b'{"input_tokens": 1}')
        tools = [tool.get("name") for tool in request.get("tools", [])]
        results = [block for message in request.get("messages", [])
                   if isinstance(message.get("content"), list)
                   for block in message["content"] if block.get("type") == "tool_result"]
        say(f"model: POST {self.path} at {now()}, {len(tools)} tools, "
            f"AskUserQuestion offered: {'AskUserQuestion' in tools}")
        if len(tools) > 1:
            say("model: tools offered:", json.dumps(tools))
            text = json.dumps([request.get("system"), request.get("messages")])
            places = [i for i in range(len(text)) if text.startswith("AskUserQuestion", i)]
            for place in places[:5]:
                say("model: AskUserQuestion in the prompt:", text[max(0, place - 150):place + 150])
        if CASE.startswith("stream") and len(tools) > 1 and not asked.is_set():
            asked.set()
            return self.slow(request.get("model"))
        if results:
            say("model: tool results received:", json.dumps(results))
            block = {"type": "text", "text": "FAKE-MODEL-DONE"}
        elif len(tools) > 1 and not asked.is_set():
            asked.set()
            block = {"type": "tool_use", "id": "toolu_probe1", "name": TOOL, "input": TOOL_INPUT}
        else:
            block = {"type": "text", "text": "ok"}
        is_tool = block["type"] == "tool_use"
        usage = {"input_tokens": 1, "output_tokens": 1}
        start = {**block, "input": {}} if is_tool else {**block, "text": ""}
        delta = ({"type": "input_json_delta", "partial_json": json.dumps(block["input"])} if is_tool
                 else {"type": "text_delta", "text": block["text"]})
        message = {"id": "msg_probe", "type": "message", "role": "assistant", "content": [],
                   "model": request.get("model"), "stop_reason": None, "stop_sequence": None,
                   "usage": usage}
        stop = "tool_use" if is_tool else "end_turn"
        if not request.get("stream"):
            message.update(content=[block], stop_reason=stop)
            return self.reply(200, "application/json", json.dumps(message).encode())
        events = [
            {"type": "message_start", "message": message},
            {"type": "content_block_start", "index": 0, "content_block": start},
            {"type": "content_block_delta", "index": 0, "delta": delta},
            {"type": "content_block_stop", "index": 0},
            {"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None},
             "usage": usage},
            {"type": "message_stop"},
        ]
        self.reply(200, "text/event-stream", "".join(
            f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events).encode())


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=server.serve_forever, daemon=True).start()

root = Path(tempfile.mkdtemp(prefix="question-trial-")).resolve()
home, work, log = root / "home", root / "work", root / "events.jsonl"
home.mkdir()
work.mkdir()
log.touch()
# The first-run questions, answered beforehand: theme, the made-up key, folder trust.
(home / ".claude.json").write_text(json.dumps({
    "hasCompletedOnboarding": True, "theme": "dark",
    "customApiKeyResponses": {"approved": [KEY[-20:]], "rejected": []},
    "projects": {str(work): {"hasTrustDialogAccepted": True}}}))
# The hook writes what it was given. In the "ask" case it also answers PermissionRequest;
# otherwise it prints nothing, as ADE's forwarder does for this event.
decision = json.dumps({"hookSpecificOutput": {"hookEventName": "PermissionRequest",
                                              "decision": {"behavior": "ask"}}})
hook = root / "hook"
hook.write_text(f"""#!{sys.executable}
import json, sys, time
event, data = sys.argv[1], json.load(sys.stdin)
with open({str(log)!r}, "a") as out:
    out.write(json.dumps({{"at": time.monotonic() - {START!r}, "event": event, "input": data}}) + "\\n")
if {CASE == "ask"!r} and event == "PermissionRequest":
    print({decision!r})
""")
hook.chmod(0o755)
settings = {"hooks": {event: [{"hooks": [{"type": "command", "command": f"'{hook}' {event}"}]}]
                      for event in EVENTS}}
if CASE == "deny":
    settings["permissions"] = {"deny": ["AskUserQuestion"]}
(root / "settings.json").write_text(json.dumps(settings))

env = {"HOME": str(home), "PATH": os.environ["PATH"], "TERM": "xterm-256color", "LANG": "C.UTF-8",
       "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{server.server_port}", "ANTHROPIC_API_KEY": KEY,
       "DISABLE_AUTOUPDATER": "1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1"}
pid, fd = pty.fork()
if pid == 0:
    os.chdir(work)
    os.execve(CLAUDE, [CLAUDE, "--settings", str(root / "settings.json"), "--debug-file", str(root / "debug.log")]
              + (["--permission-mode", "default"] if CASE.endswith("-default") else []), env)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
screen = pyte.Screen(120, 40)
stream = pyte.ByteStream(screen)
raw = b""


def pump(seconds):
    global raw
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
        raw += data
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
    while time.monotonic() < end:
        if word in text():
            return True
        if not pump(0.1):
            break
    return word in text()


def show(title):
    say(f"--- screen: {title} (at {now()} s)\n{text()}\n---")


def key(name, data):
    say(f"key: {name} at {now()}")
    os.write(fd, data)


def choose(pattern):
    for _ in range(6):
        if re.search(pattern, text()):
            return True
        key("Down", b"\x1b[B")
        pump(1)
    return False


pump(8)
show("start")
# A dialog about the settings file would stand here instead of the prompt.
if "to confirm" in text().lower():
    choose(r"❯.*Continue")
    key("Enter", b"\r")
    pump(6)
    show("after the start dialog")
key("message", b"Say hello")
pump(1)
key("Enter", b"\r")
if CASE == "deny":
    until("FAKE-MODEL-DONE", 20)
    pump(10)
    show("after the message")
elif CASE.startswith("stream"):
    say("answer on screen:", until("slow-word-3", 30), "at", now())
    show("the model is answering")
    key("Escape", b"\x1b")
else:
    word = "Do you want to proceed" if BASH else QUESTION
    say("dialog on screen:", until(word, 20), "at", now())
    # No key for 9 s: the permission_prompt notification is timed from the last key.
    pump(9)
    show("dialog left alone")
    if CASE.startswith(("esc", "bash-esc")):
        key("Escape", b"\x1b")
    else:
        if BASH:
            say("No chosen:", choose(r"❯\s*\d\.\s*No\b"))
        else:
            key("Down", b"\x1b[B")
        pump(1)
        show("choice before Enter")
        key("Enter", b"\r")
if CASE != "deny":
    pump(8)
    show("8 s later")
    # Long enough for idle_prompt, about 60 s after a finished answer.
    pump(70 if CASE.startswith(("bash", "stream")) else 2)
    show("before the second message")
    key("message", b"Say more")
    pump(1)
    key("Enter", b"\r")
    pump(8)
    show("after the second message")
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
say("=== debug log lines on the settings file and Interrupt")
debug = root / "debug.log"
lines = debug.read_text(errors="replace").splitlines() if debug.exists() else []
for line in [l for l in lines if re.search(r"Interrupt|[Ii]nvalid|[Ss]ettings (error|warning)|claude-code/settings|settings\.json", l)][:25]:
    say("debug:", line[:400])
say("=== hook events, in order")
for record in sorted(map(json.loads, log.read_text().splitlines()), key=lambda r: r["at"]):
    say(f"{record['at']:.2f} {record['event']} {json.dumps(record['input'])}")
