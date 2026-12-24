"""What a real Antigravity CLI reports of a session, without an account (ADE-644).

    agy_record.py run <agy> <scratch> <scenario>     one scenario in an empty home of its own
    agy_record.py join <scratch>                     all of them as the files of the fixture

The scenarios, messages and answers are those of the recording of 2026-12-11. The model is a stand-in
on this machine. Only paths and random ids are replaced; nothing is added, removed or reordered.
"""
import base64, fcntl, gzip, hashlib, http.server, json, os, pty, re, select, shutil, signal, socket, struct, subprocess, sys, termios, threading, time, uuid
from pathlib import Path

SCENARIOS = ["plain", "tool_approval", "clear", "cancel", "thinking", "unknown_resume", "auth_401", "quota_429"]
ORDER = ["plain", "resume", *SCENARIOS[1:]]
EVENTS = ["SessionStart", "PreInvocation", "PostInvocation", "PreToolUse", "PostToolUse", "Stop"]
ERRORS = {"auth_401": (401, "API key not valid. Please pass a valid API key.", "UNAUTHENTICATED"),
          "quota_429": (429, "Resource has been exhausted (e.g. check quota).", "RESOURCE_EXHAUSTED")}
UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


def model(scenario):
    class Model(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
            # The client also has a model name the conversation, and offers it no tools.
            agent = "run_command" in json.dumps(body.get("tools") or [])
            if agent and scenario in ERRORS:
                code, message, status = ERRORS[scenario]
                return self.say(code, "application/json", json.dumps({"error": {"code": code, "message": message, "status": status}}))
            part, usage = {"text": "Done."}, {"promptTokenCount": 100, "candidatesTokenCount": 5, "totalTokenCount": 105}
            if agent and scenario == "cancel":
                time.sleep(30)
            if agent and scenario == "thinking":
                usage = {"promptTokenCount": 100, "candidatesTokenCount": 5, "thoughtsTokenCount": 7, "totalTokenCount": 112}
            if agent and scenario == "tool_approval":
                if "functionResponse" in json.dumps(body.get("contents")):
                    usage = {"promptTokenCount": 130, "cachedContentTokenCount": 20, "candidatesTokenCount": 5, "totalTokenCount": 135}
                else:
                    part = {"functionCall": {"name": "run_command", "args": {
                        "CommandLine": "echo hello > out.txt", "WaitMsBeforeAsync": 2000, "toolSummary": "Run a command"}}}
            answer = json.dumps({"candidates": [{"content": {"role": "model", "parts": [part]}, "finishReason": "STOP", "index": 0}],
                                 "usageMetadata": usage, "modelVersion": "stand-in"})
            self.say(200, "text/event-stream", f"data: {answer}\r\n\r\n")

        def say(self, code, kind, text):
            try:
                self.send_response(code)
                self.send_header("content-type", kind)
                self.end_headers()
                self.wfile.write(text.encode())
            except OSError:
                pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server.server_port


class Launch:
    def __init__(self, agy, root, port, number, session=None):
        self.root, self.log = root, root / f"events-{number}.jsonl"
        self.log.touch()
        self.generation = root / f"generation-{number}"
        plugin = self.generation / "agy-workspace/.agents/plugins/ade"
        plugin.mkdir(parents=True)
        witness = self.generation / "witness.py"
        witness.write_text("import json, os, sys\n"
                           "row = json.dumps({'event': sys.argv[1], 'payload': json.load(sys.stdin)}) + '\\n'\n"
                           f"os.write(os.open({str(self.log)!r}, os.O_WRONLY | os.O_APPEND), row.encode())\n")
        command, hooks = f"/usr/bin/python3 -I {witness}", {}
        for event in EVENTS:
            one = {"type": "command", "command": f"{command} {event}", "timeout": 5}
            hooks[event] = [{"matcher": "", "hooks": [one]}] if "ToolUse" in event else [one]
        (plugin / "plugin.json").write_text(json.dumps(
            {"name": "ade", "displayName": "ADE", "version": "1.0.0", "description": "Reports of this session"}))
        (plugin / "hooks.json").write_text(json.dumps({"ade": hooks}))
        settings = self.generation / "agy-settings.json"
        settings.write_text(json.dumps({"statusLine": {"type": "command", "command": f"{command} statusline"}}))
        args = ["--settings", str(settings), "--add-dir", str(self.generation / "agy-workspace"),
                *(["--conversation", session] if session else [])]
        env = {"HOME": str(root / "home"), "PATH": os.environ["PATH"], "TERM": "xterm-256color", "LANG": "C.UTF-8",
               "GEMINI_API_KEY": "not-a-key", "GOOGLE_GEMINI_BASE_URL": f"http://127.0.0.1:{port}", "AGY_CLI_DISABLE_AUTO_UPDATE": "true"}
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(root / "work")
            time.sleep(0.2)
            os.execve(agy, [agy, *args], env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 80, 0, 0))
        self.wait("ready", lambda rows: any(one["payload"].get("agent_state") in ("idle", "authenticating") for one in rows), 40)
        self.pump(4)

    def rows(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()]

    def pump(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if select.select([self.fd], [], [], 0.05)[0]:
                try:
                    data = os.read(self.fd, 65536)
                except OSError:
                    return
                for asked, answer in ((b"\x1b[6n", b"\x1b[1;1R"), (b"\x1b[c", b"\x1b[?62;22c"),
                                      (b"\x1b]10;?", b"\x1b]10;rgb:ffff/ffff/ffff\x1b\\"),
                                      (b"\x1b]11;?", b"\x1b]11;rgb:0000/0000/0000\x1b\\")):
                    if asked in data:
                        os.write(self.fd, answer)

    def wait(self, label, ready, seconds):
        end = time.monotonic() + seconds
        while not ready(self.rows()):
            if time.monotonic() > end:
                sys.exit(f"SETUP: no {label}: {[row['event'] for row in self.rows()]}")
            self.pump(0.3)

    def says(self, text):
        os.write(self.fd, text.encode())
        self.pump(0.8)
        os.write(self.fd, b"\r")

    def turn(self, text, stops=1, seconds=40):
        """One message until its turn is over and the status line has said so."""
        self.says(text)
        self.wait("end of the turn", lambda rows: sum(row["event"] == "Stop" for row in rows) >= stops, seconds)
        self.pump(4)

    def close(self):
        rows = self.rows()
        try:
            os.killpg(self.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        os.waitpid(self.pid, 0)
        shutil.rmtree(self.generation)
        return rows


def pending(rows):
    return any(row["event"] == "statusline" and row["payload"].get("tool_confirmation_pending") for row in rows)


def conversation(rows):
    return [row["payload"]["conversationId"] for row in rows if row["event"] != "statusline"][-1]


def run(agy, scratch, scenario):
    try:
        socket.create_connection(("1.1.1.1", 443), 3).close()
        sys.exit("SETUP: this run has a network")
    except OSError:
        pass
    root = Path(scratch) / f"rec-{scenario}"
    cli = root / "home/.gemini/antigravity-cli"
    for folder in (root / "work", cli / "cache"):
        folder.mkdir(parents=True)
    subprocess.run(["git", "init", "-q", str(root / "work")], check=True)
    (cli / "cache/onboarding.json").write_text(json.dumps(
        {"consumerOnboardingComplete": True, "enterpriseOnboardingComplete": False, "onboardingComplete": True}))
    (cli / "settings.json").write_text(json.dumps(
        {"modelProvider": "gemini", "colorScheme": "dark", "trustedWorkspaces": [str(root / "work")]}))
    port, parts = model(scenario), {}
    tab = Launch(agy, root, port, 1, str(uuid.uuid4()) if scenario == "unknown_resume" else None)
    if scenario == "tool_approval":
        tab.says("run it")
        tab.wait("question", pending, 30)
        tab.pump(2)
        os.write(tab.fd, b"\r")
        tab.wait("end of the turn", lambda rows: any(row["event"] == "Stop" for row in rows), 40)
        tab.pump(4)
    elif scenario == "cancel":
        tab.says("hello")
        tab.wait("work", lambda rows: any(row["payload"].get("agent_state") == "working" for row in rows), 30)
        tab.pump(1)
        os.write(tab.fd, b"\x1b")
        tab.pump(5)
    else:
        first = {"plain": "say hi", "clear": "first", "thinking": "think", "unknown_resume": "hi"}.get(scenario, "hello")
        tab.turn(first, seconds=330 if scenario == "quota_429" else 40)
        if scenario == "clear":
            tab.says("/clear")
            tab.pump(4)
            tab.turn("second", stops=2)
    parts[scenario] = tab.close()
    if scenario == "plain":
        tab = Launch(agy, root, port, 2, conversation(parts["plain"]))
        tab.turn("continue")
        parts["resume"] = tab.close()
    (root / "parts.json").write_text(json.dumps(parts))
    print("RAN TO ITS END", {name: len(rows) for name, rows in parts.items()})


def join(scratch):
    parts, transcripts = {}, {}
    for scenario in SCENARIOS:
        root = Path(scratch) / f"rec-{scenario}"

        def clean(text, root=root):
            text = re.sub(re.escape(str(root)) + r"/generation-(\d+)", r"/state/agents/T/\1", text)
            return text.replace(str(root / "home"), "/home/user").replace(str(root / "work"), "/project/work")

        for name, rows in json.loads((root / "parts.json").read_text()).items():
            parts[name] = clean(json.dumps(rows))
        if scenario in ("plain", "tool_approval", "clear", "thinking", "unknown_resume"):
            last = conversation(json.loads(parts[scenario]))
            log = root / "home/.gemini/antigravity-cli/brain" / last / ".system_generated/logs/transcript.jsonl"
            text = clean(log.read_text())
            # The recording of a plain session is its first launch, as in December's.
            transcripts[scenario] = "".join(text.splitlines(True)[:2]) if scenario == "plain" else text
    ids = {}

    def named(text):
        return UUID.sub(lambda found: ids.setdefault(found[0], f"00000000-0000-4000-8000-{len(ids) + 1:012d}"), text)

    lines = [json.dumps({"scenario": name, "event": row["event"], "payload": row["payload"]}, sort_keys=False)
             for name in ORDER for row in json.loads(named(json.dumps(json.loads(parts[name]), sort_keys=True)))]
    files = {"events.jsonl": "\n".join(lines) + "\n",
             **{f"transcripts/{name}.jsonl": named(text) for name, text in transcripts.items()}}
    for name, text in files.items():
        left = re.findall(r"/home/(?!user/)[^\"\s]+|_temp|\brunner\b|[\w.]+@[\w.]+", text)
        if left:
            sys.exit(f"SETUP: a name of this machine is left in {name}: {sorted(set(left))[:5]}")
        print("FILE", name, hashlib.sha256(text.encode()).hexdigest(), base64.b64encode(gzip.compress(text.encode(), mtime=0)).decode())


if sys.argv[1] == "run":
    run(*sys.argv[2:])
else:
    join(sys.argv[2])
