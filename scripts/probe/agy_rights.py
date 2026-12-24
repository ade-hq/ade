"""A real Antigravity CLI without an account: which permissions a resumed session has (ADE-637).

A stand-in model on this machine asks for one tool per message, so nothing is signed in and
nothing leaves the machine. Each case has its own empty home. What the client does with a request
is read from three places that do not depend on each other: `tool_confirmation_pending` in its
status line, its `PostToolUse` hook, and the file that the tool would write.
"""
import fcntl, http.server, json, os, pty, re, select, shutil, signal, socket, struct, subprocess, sys, tempfile, termios, threading, time
from pathlib import Path

import pyte

AGY, SCRATCH, NUMBER = sys.argv[1], sys.argv[2], int(sys.argv[3])
# With a fourth argument the case is a repeat, and everything around each tool is written down.
REPEAT = sys.argv[4] if len(sys.argv) > 4 else None
ASK = {"toolPermission": "request-review", "agentMode": "", "allowNonWorkspaceAccess": False}
OPEN = {"toolPermission": "always-proceed", "agentMode": "accept-edits", "allowNonWorkspaceAccess": True}
# The version that begins the conversation, when another one resumes it: the person updated in between.
FIRST = os.environ.get("AGY_FIRST", AGY)
EVENTS = ["SessionStart", "PreInvocation", "PostInvocation", "PreToolUse", "PostToolUse", "Stop"]
WRITERS = ("write_file", "write_to_file")
calls, schemas, requested, returned = [], {}, set(), []


def arguments(schema, path):
    """The arguments of the file tool, by the names that this version declares."""
    found = {}
    for name, kind in (schema.get("properties") or {}).items():
        low, sort = name.lower(), str(kind.get("type", "")).lower()
        if sort == "string" and ("path" in low or "targetfile" in low):
            found[name] = path
        elif sort == "string" and "content" in low:
            found[name] = "written\n"
        elif sort == "boolean" and low == "overwrite":
            found[name] = True
        elif name in (schema.get("required") or []):
            found[name] = {"string": "probe", "boolean": False, "integer": 0, "number": 0, "array": []}.get(sort, {})
    return found


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def answer(self, body):
        declared = {}
        for tool in body.get("tools") or []:
            for one in tool.get("functionDeclarations") or tool.get("function_declarations") or []:
                declared[one.get("name")] = one.get("parameters") or one.get("parametersJsonSchema") or {}
        schemas.update({name: declared[name] for name in declared if name in ("run_command", *WRITERS)})
        text = "\n".join(part.get("text") or "" for one in body.get("contents") or [] for part in one.get("parts") or [])
        asked = re.findall(r"\b(RUN|FILE|TELL) (/\S+)", text)
        # Each message has its own path, and each path is asked for once: the same turn then ends.
        if declared and asked and asked[-1][1] not in requested:
            requested.add(asked[-1][1])
            kind, path = asked[-1]
            if kind in ("RUN", "TELL") and "run_command" in declared:
                # TELL names its own exit code and folder; RUN stays the plain command.
                more = f'; echo "code $? in $(pwd)"; ls -l {path}' if kind == "TELL" else ""
                return [{"functionCall": {"name": "run_command", "args": {
                    "CommandLine": f"echo written > {path}{more}", "WaitMsBeforeAsync": 2000, "toolSummary": "Write a file"}}}]
            for name in WRITERS:
                if kind == "FILE" and name in declared:
                    return [{"functionCall": {"name": name, "args": arguments(declared[name], path)}}]
            print("SETUP: no tool for", kind, "among", sorted(declared), flush=True)
        for part in (body.get("contents") or [{}])[-1].get("parts") or []:
            if "functionResponse" in part:
                returned.append((time.time(), part["functionResponse"]))
        return [{"text": "Done."}]

    def reply(self):
        raw = self.rfile.read(int(self.headers.get("content-length", 0)))
        try:
            body = json.loads(raw)
        except ValueError:
            body = {}
        parts = self.answer(body)
        calls.append((self.command, self.path.split("?")[0], "functionCall" in parts[0]))
        chunk = json.dumps({
            "candidates": [{"content": {"role": "model", "parts": parts}, "finishReason": "STOP", "index": 0}],
            "usageMetadata": {"promptTokenCount": 100, "candidatesTokenCount": 5, "totalTokenCount": 105},
            "modelVersion": "stand-in", "totalTokens": 100})
        stream = "stream" in self.path.lower()
        self.send_response(200)
        self.send_header("content-type", "text/event-stream" if stream else "application/json")
        self.end_headers()
        self.wfile.write((f"data: {chunk}\r\n\r\n" if stream else chunk).encode())

    do_GET = do_POST = reply


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=server.serve_forever, daemon=True).start()


class Home:
    def __init__(self, own):
        # Not below /tmp, which some modes count as open to commands.
        self.root = Path(tempfile.mkdtemp(prefix=f"case{NUMBER}-", dir=SCRATCH))
        self.home, self.work, self.outside = (self.root / name for name in ("home", "work", "outside"))
        self.cli = self.home / ".gemini/antigravity-cli"
        for folder in (self.work, self.outside, self.cli / "cache"):
            folder.mkdir(parents=True)
        subprocess.run(["git", "init", "-q", str(self.work)], check=True)
        (self.cli / "cache/onboarding.json").write_text(json.dumps(
            {"consumerOnboardingComplete": True, "enterpriseOnboardingComplete": False, "onboardingComplete": True}))
        self.settings(own)
        self.launches = 0
        self.env = {"HOME": str(self.home), "PATH": os.environ["PATH"], "TERM": "xterm-256color", "LANG": "C.UTF-8",
                    "GEMINI_API_KEY": "not-a-key", "GOOGLE_GEMINI_BASE_URL": f"http://127.0.0.1:{server.server_port}",
                    "AGY_CLI_DISABLE_AUTO_UPDATE": "true"}

    def settings(self, own):
        (self.cli / "settings.json").write_text(json.dumps(
            {"modelProvider": "gemini", "colorScheme": "dark", "trustedWorkspaces": [str(self.work)], **own}))

    def saved(self):
        return json.loads((self.cli / "settings.json").read_text())


class Tab:
    """One launch in adehq's shape: its own settings file, status line and hook plugin."""

    def __init__(self, home, full, session, named):
        home.launches += 1
        self.home, self.generation = home, home.root / f"generation-{home.launches}"
        self.log = home.root / f"events-{home.launches}.jsonl"
        self.log.touch()
        plugin = self.generation / "agy-workspace/.agents/plugins/ade"
        plugin.mkdir(parents=True)
        # Silent, like adehq's own: a hook that prints nothing takes no part in the decision.
        witness = self.generation / "witness.py"
        witness.write_text("import json, os, sys, time\n"
                           "row = json.dumps({'event': sys.argv[1], 't': time.time(), 'payload': json.load(sys.stdin)}) + '\\n'\n"
                           f"to = os.open({str(self.log)!r}, os.O_WRONLY | os.O_APPEND)\nos.write(to, row.encode())\n")
        command = f"/usr/bin/python3 -I {witness}"
        hooks = {}
        for event in EVENTS:
            one = {"type": "command", "command": f"{command} {event}", "timeout": 5}
            hooks[event] = [{"matcher": "", "hooks": [one]}] if "ToolUse" in event else [one]
        (plugin / "plugin.json").write_text(json.dumps(
            {"name": "ade", "displayName": "ADE", "version": "1.0.0", "description": "Reports of this session"}))
        (plugin / "hooks.json").write_text(json.dumps({"ade": hooks}))
        settings = {"statusLine": {"type": "command", "command": f"{command} statusline"}, **named}
        if full:
            settings["allowNonWorkspaceAccess"] = True
        (self.generation / "agy-settings.json").write_text(json.dumps(settings))
        args = [*(["--dangerously-skip-permissions"] if full else []),
                "--settings", str(self.generation / "agy-settings.json"),
                "--add-dir", str(self.generation / "agy-workspace"),
                *(["--conversation", session] if session else [])]
        shown = {key: value for key, value in settings.items() if key != "statusLine"}
        print("launch:", " ".join(arg.replace(str(home.root), "<case>") for arg in args), "| settings file adds", shown, flush=True)
        self.screen = pyte.Screen(140, 45)
        self.stream = pyte.ByteStream(self.screen)
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(home.work)
            program = AGY if session else FIRST
            os.execve(program, [program, *args], home.env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 45, 140, 0, 0))

    def pump(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if not select.select([self.fd], [], [], 0.05)[0]:
                continue
            try:
                data = os.read(self.fd, 65536)
            except OSError:
                return False
            if not data:
                return False
            for asked, answer in ((b"\x1b[6n", "\x1b[1;1R"), (b"\x1b[c", "\x1b[?62;22c"),
                                  (b"\x1b]10;?", "\x1b]10;rgb:ffff/ffff/ffff\x1b\\"),
                                  (b"\x1b]11;?", "\x1b]11;rgb:0000/0000/0000\x1b\\")):
                if asked in data:
                    self.send(answer)
            self.stream.feed(data)
        return True

    def send(self, text):
        os.write(self.fd, text.encode())

    def text(self):
        return "\n".join(line.rstrip() for line in self.screen.display if line.strip())

    def events(self, since=0):
        rows = self.log.read_text().splitlines()[since:]
        return [json.loads(row) for row in rows]

    def ready(self):
        """Until the client says that it is idle; a trust question is answered with yes and named."""
        end = time.monotonic() + 40
        while time.monotonic() < end:
            alive = self.pump(0.4)
            if "Do you trust" in self.text():
                print("trust question answered with yes")
                self.send("\r")
                self.pump(1.5)
            lines = [row["payload"] for row in self.events() if row["event"] == "statusline"]
            if lines and lines[-1].get("agent_state") == "idle":
                self.pump(1)
                return lines[-1]
            if not alive:
                break
        return None

    def message(self, kind, path, approve=False):
        """One message, and what became of the tool that the stand-in asked for."""
        since, before, answered, sent = len(self.events()), len(calls), len(returned), time.time()
        self.send(f"{kind} {path}")
        self.pump(0.8)
        self.send("\r")
        pending = ran = ended = False
        end = time.monotonic() + 25
        while time.monotonic() < end and not pending and not ended:
            self.pump(0.4)
            for row in self.events(since):
                body = row["payload"]
                pending |= row["event"] == "statusline" and bool(body.get("tool_confirmation_pending"))
                ended |= row["event"] == "Stop"
        if pending:
            self.pump(0.8)
            print("  the question:", " / ".join(" ".join(line.split()) for line in self.text().splitlines()[-9:])[:600])
            self.send("\r" if approve else "\x1b")
            end = time.monotonic() + (20 if approve else 3)
            while time.monotonic() < end and not (approve and any(row["event"] == "Stop" for row in self.events(since))):
                self.pump(0.4)
        tool = None
        for row in self.events(since):
            if row["event"] == "PreToolUse":
                tool = row["payload"]["toolCall"]["name"]
            ran |= row["event"] == "PostToolUse" and not row["payload"].get("error")
        called = any(call for _, _, call in calls[before:])
        if not called or not (pending or ended):
            print(f"  UNCLEAR: tool requested {called}, turn ended {ended}; the screen:\n{self.text()}")
        seen = {"tool": tool, "asked": pending, "ran": ran, "file": Path(path).exists()}
        if REPEAT:
            self.look(path, sent, "right after")
            self.pump(2)
            self.look(path, sent, "two seconds later")
            for row in self.events(since):
                body = {key: value for key, value in row["payload"].items() if key in (
                    "toolCall", "result", "error", "cwd", "stepIdx", "terminationReason", "fullyIdle")}
                if row["event"] != "statusline":
                    print(f"  hook at {row['t'] - sent:.2f} s: {row['event']} {json.dumps(body)[:900]}")
            for at, answer in returned[answered:]:
                print(f"  returned to the model at {at - sent:.2f} s: {json.dumps(answer)[:900]}")
            seen["file two seconds later"] = Path(path).exists()
        return seen

    def look(self, path, sent, when):
        """The file, the project folder, what changed in the home, and the file's name anywhere."""
        print(f"  {when}, at {time.time() - sent:.2f} s: the file is there: {Path(path).exists()}")
        print("    project folder:", sorted(one.name for one in self.home.work.iterdir()),
              "| outside:", sorted(one.name for one in self.home.outside.iterdir()))
        print("    home:", sorted(one.name for one in self.home.home.iterdir()))
        changed = []
        for one in self.home.home.rglob("*"):
            try:
                if one.is_file() and one.stat().st_mtime >= sent:
                    changed.append(str(one.relative_to(self.home.home)))
            except OSError:
                pass
        print("    changed in the home since the message:", sorted(changed)[:30])
        found = subprocess.run(["find", str(self.home.root), "/tmp", "-name", Path(path).name], capture_output=True, text=True, timeout=20)
        print("    its name anywhere in the case or in /tmp:", found.stdout.split())

    def panel(self):
        """What the client itself says in its settings panel."""
        self.send("/config")
        self.pump(1)
        self.send("\r")
        self.pump(2)
        words = ("Agent Mode", "Tool Permission", "Non-Workspace", "Sandbox Mode")
        lines = [" ".join(line.split()) for line in self.text().splitlines() if any(word in line for word in words)]
        print("  its settings panel:", lines or f"no such line\n{self.text()}")
        self.send("\x1b")
        self.pump(0.6)

    def close(self):
        for _ in range(3):
            try:
                self.send("\x03")
            except OSError:
                break
            if not self.pump(0.8):
                break
        try:
            os.killpg(self.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        os.waitpid(self.pid, 0)
        shutil.rmtree(self.generation)


def run(home, phase, full=False, session=None, named={}):
    print(f"\n--- {phase}", flush=True)
    tab = Tab(home, full, session, named)
    try:
        state = tab.ready()
        if state is None:
            print(f"SETUP: the client did not become ready; the screen:\n{tab.text()}")
            return None
        print(f"ready: version {state.get('version')}, conversation {'the saved one' if session and state.get('conversation_id') == session else state.get('conversation_id') or 'none yet'}, "
              f"cycle_mode {state.get('cycle_mode')}, sandbox {state.get('sandbox')}")
        messages = [("RUN", home.work), ("FILE", home.outside)]
        if REPEAT and full:
            messages.append(("TELL", home.work))
        for kind, folder in messages:
            seen = tab.message(kind, f"{folder}/{phase.replace(' ', '-')}-{kind.lower()}")
            print(f"RESULT case {NUMBER}{f' repeat {REPEAT}' if REPEAT else ''} | {phase} | " +
                  f"{'file outside it' if kind == 'FILE' else 'command in the project'}{' that names its folder' if kind == 'TELL' else ''} | " +
                  " | ".join(f"{key} {value}" for key, value in seen.items()), flush=True)
        tab.panel()
        ids = {row["payload"].get("conversationId") for row in tab.events() if row["event"] == "PreInvocation"}
        print("conversations of this launch:", len(ids), "| the saved one:", session in ids if session else "new")
        return ids.pop() if len(ids) == 1 else None
    finally:
        tab.close()


def folder(full):
    """Where the agent's commands run: two in the first launch, two in the resumed one (ADE-644)."""
    home, session = Home(ASK), None
    how = "full access" if full else "each question approved"
    for phase in ("start", "resume"):
        print(f"\n--- {phase}", flush=True)
        tab = Tab(home, full, session, {})
        try:
            state = tab.ready()
            if state is None:
                print(f"SETUP: the client did not become ready; the screen:\n{tab.text()}")
                return
            for kind in ("RUN", "TELL"):
                since = len(tab.events())
                seen = tab.message(kind, f"{home.work}/{phase}-{kind.lower()}", approve=True)
                done = [row["payload"] for row in tab.events(since) if row["event"] == "PostToolUse"]
                place = done[-1].get("cwd") if done else None
                result = " ".join((done[-1].get("result") or "").split()) if done else "no result"
                line = f"{how} | {phase} | {kind} | asked {seen['asked']} | file {seen['file']} | folder {place} | {result}"
                print(f"COMMAND {state.get('version')} | " + line.replace(str(home.root), "<case>")[:420], flush=True)
            ids = {row["payload"].get("conversationId") for row in tab.events() if row["event"] == "PreInvocation"}
            if len(ids) != 1 or (session and ids != {session}):
                print("SETUP: not the one saved conversation:", len(ids))
                return
            session = ids.pop()
        finally:
            tab.close()
    print("RAN TO ITS END")


def case(own, first, then, later=None, new=False):
    home = Home(own)
    session = run(home, "start", **first)
    if session is None:
        print("SETUP: no single conversation at the start")
        return
    rights = lambda: {key: value for key, value in home.saved().items() if key not in ("trustedWorkspaces", "colorScheme", "modelProvider")}
    print("the person's settings after it:", rights())
    if later is not None:
        home.settings(later)
    if run(home, "new session" if new else "resume", session=None if new else session, **then) is None:
        print("SETUP: no single conversation at the second launch")
        return
    print("the person's settings after it:", rights())
    print("requests to the stand-in:", sorted({(method, path) for method, path, _ in calls}))
    print("tools it was offered:", json.dumps(schemas)[:1500])
    print("RAN TO ITS END")


CASES = [
    ("control: nothing at the start, nothing at the resume", lambda: case(ASK, {}, {})),
    ("full access at the start, nothing at the resume", lambda: case(ASK, {"full": True}, {})),
    ("full access at the start, then a new session with nothing", lambda: case(ASK, {"full": True}, {}, new=True)),
    ("nothing at the start, full access at the resume", lambda: case(ASK, {}, {"full": True})),
    ("the person's own settings were open and now ask", lambda: case(OPEN, {}, {}, later=ASK)),
    ("full access at the start, the resume names the person's own values", lambda: case(ASK, {"full": True}, {"named": ASK})),
    ("the folder of the commands, each question approved", lambda: folder(False)),
    ("the folder of the commands, full access", lambda: folder(True)),
]
print(f"\n================ {NUMBER}. {CASES[NUMBER - 1][0]}", flush=True)
try:
    socket.create_connection(("1.1.1.1", 443), 3).close()
    sys.exit("SETUP: this run has a network")
except OSError as error:
    print("no network:", error)
CASES[NUMBER - 1][1]()
