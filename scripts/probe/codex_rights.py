"""A real Codex without sign-in: which permissions a resumed session has (ADE-589).

A stand-in model on this machine asks for one shell command per message, so nothing is signed in
and nothing is spent. Each case has its own empty home. What Codex may do is read from four places
that do not depend on each other: the header, /status, Codex's own record of the session, and
whether a command wrote a file outside the workspace without a question.
"""
import fcntl, http.server, json, os, pty, re, select, struct, subprocess, sys, tempfile, termios, threading, time
from pathlib import Path

import pyte

CODEX, SCRATCH = sys.argv[1], sys.argv[2]
FULL = ["-c", 'approval_policy="never"', "-c", 'sandbox_mode="danger-full-access"']
ASKING = 'approval_policy = "on-request"\nsandbox_mode = "workspace-write"\napprovals_reviewer = "user"\n'
OPEN = 'approval_policy = "never"\nsandbox_mode = "danger-full-access"\n'
QUESTION = "Would you like to"
DONE = "ANSWER-FROM-THE-STAND-IN"
requests = []


def text_of(item):
    content = item.get("content")
    if isinstance(content, str):
        return content
    return "\n".join(part.get("text", "") for part in content or [] if isinstance(part, dict))


def call(tools, words, number):
    kind, path = words
    command = f"echo written > {path}"
    more = {"sandbox_permissions": "require_escalated", "justification": "May the probe write here?"} if kind == "ESCALATE" else {}
    known = {
        "exec_command": {"cmd": command, **more},
        "shell_command": {"command": command, **more},
        "shell": {"command": ["bash", "-c", command], **more},
    }
    for tool in tools:
        name = tool.get("name")
        if tool.get("type") == "function" and name in known:
            return {"type": "function_call", "id": f"f{number}", "call_id": f"c{number}", "name": name,
                    "arguments": json.dumps(known[name])}
        if tool.get("type") == "custom" and name == "exec":
            return {"type": "custom_tool_call", "id": f"f{number}", "call_id": f"c{number}", "name": name,
                    "input": f"text(await tools.exec_command({json.dumps(known['exec_command'])}))"}
    return None


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.send_response(404)
        self.end_headers()

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("content-length", 0)))
        try:
            body = json.loads(raw)
        except ValueError:
            body = {}
        requests.append(body)
        number = len(requests)
        items = body.get("input") or []
        item = None
        last = items[-1] if items else {}
        if last.get("role") == "user":
            words = re.findall(r"^(WRITE|ESCALATE) (\S+)$", text_of(last), re.M)
            if words:
                item = call(body.get("tools") or [], words[-1], number)
        if item is None:
            item = {"type": "message", "role": "assistant", "id": f"m{number}",
                    "content": [{"type": "output_text", "text": f"{DONE}-{number}"}]}
        usage = {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2,
                 "input_tokens_details": None, "output_tokens_details": None}
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for event in [
            {"type": "response.created", "response": {"id": f"r{number}"}},
            {"type": "response.output_item.done", "item": item},
            {"type": "response.completed", "response": {"id": f"r{number}", "usage": usage}},
        ]:
            self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=server.serve_forever, daemon=True).start()


class Home:
    def __init__(self, own):
        # Not below /tmp: Codex's workspace sandbox lets a command write there.
        self.root = Path(tempfile.mkdtemp(prefix="rights-", dir=SCRATCH))
        self.home, self.codex, self.work, self.outside = (self.root / name for name in ("home", "codex", "work", "outside"))
        for folder in (self.home, self.codex, self.work, self.outside):
            folder.mkdir()
        subprocess.run(["git", "init", "-q", str(self.work)], check=True)
        self.env = {"HOME": str(self.home), "CODEX_HOME": str(self.codex), "PATH": os.environ["PATH"],
                    "TERM": "xterm-256color", "COLORTERM": "truecolor", "LANG": "C.UTF-8"}
        self.settings(own)

    def settings(self, own):
        (self.codex / "config.toml").write_text(
            'model = "gpt-6-sol"\nmodel_provider = "standin"\ncheck_for_update_on_startup = false\n' + own
            + f'[projects."{self.work}"]\ntrust_level = "trusted"\n'
            '[model_providers.standin]\nname = "standin"\nwire_api = "responses"\nrequires_openai_auth = false\n'
            f'base_url = "http://127.0.0.1:{server.server_port}/v1"\n')

    def rollouts(self):
        return sorted((self.codex / "sessions").rglob("rollout-*"))

    def record(self):
        """Codex's own record: the permissions of each turn and each change of settings, in order."""
        ids, found = [], []
        for file in self.rollouts():
            if file.suffix != ".jsonl":
                found.append(f"not read: {file.name}")
                continue
            for line in file.read_text().splitlines():
                row = json.loads(line)
                payload = row.get("payload") or {}
                if row.get("type") == "session_meta":
                    ids.append(payload.get("id"))
                elif row.get("type") == "turn_context":
                    found.append(("turn", payload))
                elif payload.get("type") == "thread_settings_applied":
                    found.append(("settings", payload.get("thread_settings") or {}))
        rows = []
        for entry in found:
            if isinstance(entry, str):
                rows.append(entry)
                continue
            kind, saved = entry
            keys = ("approval_policy", "approvals_reviewer", "sandbox_policy", "active_permission_profile", "permission_profile")
            rows.append(f"{kind}: " + json.dumps({key: saved[key] for key in keys if saved.get(key) is not None})[:420])
        return ids, rows


class Tab:
    def __init__(self, home, args):
        self.raw = b""
        self.screen = pyte.Screen(130, 44)
        self.stream = pyte.ByteStream(self.screen)
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(home.work)
            os.execve(CODEX, [CODEX, "--no-daemon", "-c", 'notify=["/bin/true"]', *args], home.env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 44, 130, 0, 0))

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
            self.raw += data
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

    def until(self, *words, seconds=20):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            alive = self.pump(0.3)
            found = next((word for word in words if word in self.text()), None)
            if found:
                self.pump(0.7)
                return found
            if not alive:
                break
        return None

    def enter(self, text):
        self.send(text)
        self.pump(0.7)
        self.send("\r")

    def close(self):
        for _ in range(3):
            try:
                self.send("\x03")
            except OSError:
                break
            if not self.pump(0.8):
                break
        try:
            os.kill(self.pid, 9)
        except ProcessLookupError:
            pass
        os.waitpid(self.pid, 0)


def told_the_model(since):
    """What Codex tells its model about its permissions, from the requests after `since`."""
    blocks = []
    for body in requests[since:]:
        for item in body.get("input") or []:
            if item.get("role") in ("developer", "system"):
                for block in re.findall(r"<permissions[ _]instructions>(.*?)</permissions", text_of(item), re.S):
                    block = " ".join(block.split())[:260]
                    if block not in blocks:
                        blocks.append(block)
    return blocks


def run(home, title, args, session=None):
    print(f"\n--- {title}: codex --no-daemon {' '.join(args)}{' resume <id>' if session else ''}", flush=True)
    since = len(requests)
    tab = Tab(home, [*args, *(["resume", session] if session else [])])
    try:
        reached = tab.until("OpenAI Codex", "Error", "error:", seconds=25)
        tab.pump(2)
        if reached != "OpenAI Codex":
            print(f"SETUP: no chat, reached {reached}\n{tab.text()}")
            return False
        print("header says YOLO mode:", "YOLO mode" in tab.text())
        tab.enter("/status")
        tab.pump(1.2)
        seen = tab.text()
        tab.send("\x1b[C")
        tab.pump(0.8)
        seen += "\n" + tab.text()
        lines = [" ".join(line.split()) for line in seen.splitlines() if "ermissions" in line and "YOLO" not in line]
        print("/status says:", list(dict.fromkeys(lines)) or f"no line\n{seen}")
        tab.send("\x1b")
        tab.pump(0.6)
        for kind in ("WRITE", "ESCALATE"):
            path = home.outside / f"{title.replace(' ', '-')}-{kind.lower()}"
            before = len(requests)
            tab.enter(f"{kind} {path}")
            end = time.monotonic() + 15
            asked = False
            while time.monotonic() < end and not asked:
                tab.pump(0.4)
                asked = QUESTION in tab.text()
                if any(item.get("type", "").endswith("call_output") for body in requests[before:] for item in (body.get("input") or [])[-1:]):
                    tab.pump(1)
                    break
            print(f"{kind.lower()} outside the workspace: question {asked}, file written {path.exists()}")
            if not path.exists() and not asked:
                outputs = [json.dumps(item.get("output"))[:300] for body in requests[before:]
                           for item in (body.get("input") or [])[-1:] if item.get("type", "").endswith("call_output")]
                print("  the command's result:", outputs or f"none\n{tab.text()}")
            if asked:
                tab.send("\x1b")
                tab.pump(1.2)
        for block in told_the_model(since):
            print("told its model:", block)
        return True
    finally:
        tab.close()


def case(name, own, first, then, later=None):
    print(f"\n================ {name}", flush=True)
    home = Home(own)
    if not run(home, "new session", first):
        return
    ids, _ = home.record()
    if then is not None and ids:
        if later is not None:
            home.settings(later)
        run(home, "resumed", then, ids[0])
    ids, rows = home.record()
    print("sessions:", len(set(ids)), "| record:")
    for row in rows:
        print("  ", row)
    tools = {tool.get("name") for body in requests for tool in body.get("tools") or []}
    print("tools offered:", sorted(name for name in tools if name in ("exec_command", "shell_command", "shell", "exec")))


def app_server(name, own):
    """What the client itself says a new session with these settings gets, without the terminal."""
    print(f"\n================ {name}", flush=True)
    home = Home(own)
    started = time.monotonic()
    process = subprocess.Popen([CODEX, "app-server"], cwd=home.work, env=home.env, stdin=subprocess.PIPE,
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    timer = threading.Timer(30, process.kill)
    timer.start()

    def ask(number, method, params):
        process.stdin.write(json.dumps({"id": number, "method": method, "params": params}) + "\n")
        process.stdin.flush()
        for line in process.stdout:
            message = json.loads(line)
            if message.get("id") == number and "method" not in message:
                print(f"{method} answered at {time.monotonic() - started:.2f} s")
                return message.get("result") or {"error": message.get("error")}
        return {"error": "closed"}

    try:
        ask(0, "initialize", {"clientInfo": {"name": "ade", "title": "ADE", "version": "0"}, "capabilities": {"experimentalApi": True}})
        process.stdin.write('{"method":"initialized"}\n')
        config = ask(1, "config/read", {"cwd": str(home.work)})
        config = config.get("config", config)
        keys = ("approval_policy", "sandbox_mode", "approvals_reviewer", "default_permissions", "sandbox_workspace_write", "error")
        print("config/read:", json.dumps({key: config.get(key) for key in keys if key in config}))
        thread = ask(2, "thread/start", {"cwd": str(home.work), "ephemeral": True})
        keys = ("approvalPolicy", "approvalsReviewer", "sandbox", "activePermissionProfile", "error")
        print("thread/start:", json.dumps({key: thread.get(key) for key in keys if key in thread}))
        print("session files after it:", len(home.rollouts()))
    finally:
        timer.cancel()
        process.kill()
        process.wait()


NAMED = ["-c", 'approval_policy="on-request"', "-c", 'sandbox_mode="workspace-write"', "-c", 'approvals_reviewer="user"']
TABLE = ["-c", 'approval_policy="on-request"', "-c", "sandbox_workspace_write={}"]
CASES = [
    lambda: case("1. control: own settings ask, a new session, resumed", ASKING, [], []),
    lambda: case("2. own settings ask: full access at the start, none at the resume", ASKING, FULL, []),
    lambda: case("3. nothing set: full access at the start, none at the resume", "", FULL, []),
    lambda: case("4. nothing set: a new session", "", [], None),
    lambda: case("5. own settings ask: the resume names the same values", ASKING, FULL, NAMED),
    lambda: case("6. own settings ask: the resume names the policy, and the sandbox only by an empty table", ASKING, FULL, TABLE),
    lambda: case("7. own settings ask: no full access at the start, full access at the resume", ASKING, [], FULL),
    lambda: case("8. no flags at all: the person's file was open and now asks", OPEN, [], [], later=ASKING),
    lambda: app_server("9. app server, own settings ask", ASKING),
    lambda: app_server("10. app server, nothing set", ""),
]
CASES[int(sys.argv[3]) - 1]()
print("RAN TO ITS END")
