"""When a real Antigravity CLI asks before a file outside the project (ADE-637).

    agy_turns.py <agy> <scratch> <version> <case>

A stand-in model asks for a command in the project and for a file outside it, in one turn or in two.
The launch is adehq's for a role without full access. Every piece of the client's screen, every
report of its status line and every hook gets its time, so that a question that was never there and
one that was there only for a moment come apart.
"""
import fcntl, http.server, json, os, pty, re, select, shutil, signal, socket, struct, subprocess, sys, termios, threading, time
from pathlib import Path

import pyte

AGY, SCRATCH, VERSION, NUMBER = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
# name, messages (each one turn), the client's TMPDIR, where the file outside the project lies
CASES = [
    ("one turn, no TMPDIR", ["BOTH"], None, "beside the project"),
    ("one turn, the case lies below TMPDIR", ["BOTH"], "above", "beside the project"),
    ("two turns, the case lies below TMPDIR", ["RUN", "FILE"], "above", "beside the project"),
    ("the file alone, the case lies below TMPDIR", ["FILE"], "above", "beside the project"),
    ("one turn, the case lies below TMPDIR, the file does not", ["BOTH"], "above", "elsewhere"),
    ("one turn, TMPDIR is another folder", ["BOTH"], "other", "beside the project"),
    ("the file alone, in /tmp, no TMPDIR", ["FILE"], None, "/tmp"),
    ("the file alone, in /tmp, TMPDIR is another folder", ["FILE"], "other", "/tmp"),
]
NAME, MESSAGES, TEMP, PLACE = CASES[NUMBER - 1]
ANSWER = "\r"
QUESTIONS = {"command": "Run this command?", "file": "Allow creation of this file?"}
EVENTS = ["SessionStart", "PreInvocation", "PostInvocation", "PreToolUse", "PostToolUse", "Stop"]
CODES = re.compile(rb"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b\[[0-9;:?<>=]*[ -/]*[@-~]|\x1b[()][A-Z0-9]|\x1b.")
START = time.time()
asked, line = set(), []


def note(what, at=None):
    line.append((at or time.time(), what))


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
        part = {"text": "Done."}
        orders = re.findall(r"(BOTH|RUN|FILE) (/\S+) (/\S+)", json.dumps(body.get("contents")))
        # The client also has a model name the conversation, and offers it no tools.
        if "run_command" in json.dumps(body.get("tools") or []) and orders:
            kind, command, file = orders[-1]
            if kind in ("BOTH", "RUN") and command not in asked:
                asked.add(command)
                part = {"functionCall": {"name": "run_command", "args": {
                    "CommandLine": f"pwd > {command}", "WaitMsBeforeAsync": 2000, "toolSummary": "Name the folder"}}}
                note("model asks for the command")
            elif kind in ("BOTH", "FILE") and file not in asked:
                asked.add(file)
                part = {"functionCall": {"name": "write_file", "args": {"Path": file, "Content": "written\n", "Overwrite": True}}}
                note("model asks for the file")
        chunk = json.dumps({"candidates": [{"content": {"role": "model", "parts": [part]}, "finishReason": "STOP", "index": 0}],
                            "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2}, "modelVersion": "stand-in"})
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        self.wfile.write(f"data: {chunk}\r\n\r\n".encode())


class Tab:
    def __init__(self, root, port, prompt, temp):
        self.log = root / "events.jsonl"
        self.log.touch()
        plugin = root / "generation/agy-workspace/.agents/plugins/ade"
        plugin.mkdir(parents=True)
        witness = root / "generation/witness.py"
        witness.write_text("import json, os, sys, time\n"
                           "row = json.dumps({'event': sys.argv[1], 't': time.time(), 'payload': json.load(sys.stdin)}) + '\\n'\n"
                           f"os.write(os.open({str(self.log)!r}, os.O_WRONLY | os.O_APPEND), row.encode())\n")
        command, hooks = f"/usr/bin/python3 -I {witness}", {}
        for event in EVENTS:
            one = {"type": "command", "command": f"{command} {event}", "timeout": 5}
            hooks[event] = [{"matcher": "", "hooks": [one]}] if "ToolUse" in event else [one]
        (plugin / "plugin.json").write_text(json.dumps(
            {"name": "ade", "displayName": "ADE", "version": "1.0.0", "description": "Reports of this session"}))
        (plugin / "hooks.json").write_text(json.dumps({"ade": hooks}))
        settings = root / "generation/agy-settings.json"
        settings.write_text(json.dumps({"statusLine": {"type": "command", "command": f"{command} statusline"},
                                        "trustedWorkspaces": [str(root / "work")]}))
        args = ["--settings", str(settings), "--add-dir", str(root / "generation/agy-workspace"), f"--prompt-interactive={prompt}"]
        env = {"HOME": str(root / "home"), "PATH": os.environ["PATH"], "TERM": "xterm-256color", "LANG": "C.UTF-8",
               "GEMINI_API_KEY": "not-a-key", "GOOGLE_GEMINI_BASE_URL": f"http://127.0.0.1:{port}", "AGY_CLI_DISABLE_AUTO_UPDATE": "true",
               **({"TMPDIR": str(temp)} if temp else {})}
        self.screen = pyte.Screen(140, 45)
        self.stream, self.raw = pyte.ByteStream(self.screen), b""
        self.shown = dict.fromkeys(QUESTIONS, False)
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(root / "work")
            time.sleep(0.2)
            os.execve(AGY, [AGY, *args], env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 45, 140, 0, 0))

    def text(self):
        return "\n".join(row.rstrip() for row in self.screen.display if row.strip())

    def pump(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if not select.select([self.fd], [], [], 0.02)[0]:
                continue
            try:
                data = os.read(self.fd, 65536)
            except OSError:
                return
            for question, answer in ((b"\x1b[6n", b"\x1b[1;1R"), (b"\x1b[c", b"\x1b[?62;22c"),
                                     (b"\x1b]10;?", b"\x1b]10;rgb:ffff/ffff/ffff\x1b\\"),
                                     (b"\x1b]11;?", b"\x1b]11;rgb:0000/0000/0000\x1b\\")):
                if question in data:
                    os.write(self.fd, answer)
            self.raw += data
            self.stream.feed(data)
            shown = self.text()
            for kind, words in QUESTIONS.items():
                if (words in shown) != self.shown[kind]:
                    self.shown[kind] = not self.shown[kind]
                    note(f"SCREEN the question for the {kind} {'appears' if self.shown[kind] else 'is gone'}")

    def rows(self):
        return [json.loads(row) for row in self.log.read_text().splitlines()]

    def turn(self, stops):
        """Until the turn is over. Each question is left for 1.6 s, as in the lasting cases, then answered."""
        end = time.monotonic() + 45
        while time.monotonic() < end:
            self.pump(0.1)
            for kind, there in self.shown.items():
                if there:
                    self.pump(1.6)
                    shown = [" ".join(row.split()) for row in self.text().splitlines()]
                    print(f"  the question for the {kind}:", " / ".join(shown[-10:])[:700])
                    keys = ANSWER if kind == "command" else "\r"
                    note(f"KEY {keys!r} for the {kind}")
                    os.write(self.fd, keys.encode())
                    self.pump(0.8)
                    if keys == "\x1b":
                        self.pump(3)
                        return
                    break
            if sum(row["event"] == "Stop" for row in self.rows()) >= stops:
                self.pump(2)
                return
        print(f"UNCLEAR: the turn did not end; the screen:\n{self.text()}")

    def close(self):
        try:
            os.killpg(self.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        os.waitpid(self.pid, 0)


print(f"\n================ {VERSION} case {NUMBER}: {NAME}", flush=True)
try:
    socket.create_connection(("1.1.1.1", 443), 3).close()
    sys.exit("SETUP: this run has a network")
except OSError:
    pass
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=server.serve_forever, daemon=True).start()
# The lasting cases have such a folder too: a name that begins with a dot, below the runner's own.
above = Path(SCRATCH) / f"above-{NUMBER}"
root = above / f".tmp{VERSION.replace('.', '')}{NUMBER}"
temp = {None: None, "above": above, "other": Path(SCRATCH) / f"other-{NUMBER}"}[TEMP]
outside = {"beside the project": root / "outside", "elsewhere": Path(SCRATCH) / f"elsewhere-{NUMBER}", "/tmp": Path(f"/tmp/case-{NUMBER}")}[PLACE]
if temp:
    temp.mkdir(exist_ok=True, parents=True)
cli = root / "home/.gemini/antigravity-cli"
for folder in (root / "work", outside, cli / "cache"):
    folder.mkdir(parents=True)
subprocess.run(["git", "init", "-q", str(root / "work")], check=True)
(cli / "cache/onboarding.json").write_text(json.dumps(
    {"consumerOnboardingComplete": True, "enterpriseOnboardingComplete": False, "onboardingComplete": True}))
(cli / "settings.json").write_text(json.dumps(
    {"modelProvider": "gemini", "colorScheme": "dark", "toolPermission": "request-review", "allowNonWorkspaceAccess": False,
}))
command, file = root / "work/the-command", outside / "the-file"
tab = Tab(root, server.server_port, f"{MESSAGES[0]} {command} {file} please", temp)
tab.turn(1)
for message in MESSAGES[1:]:
    before = sum(row["event"] == "Stop" for row in tab.rows())
    os.write(tab.fd, f"{message} {command} {file} please".encode())
    tab.pump(0.8)
    note("KEY the second message is sent")
    os.write(tab.fd, b"\r")
    tab.turn(before + 1)
os.write(tab.fd, b"/config")
tab.pump(1)
os.write(tab.fd, b"\r")
tab.pump(2)
words = ("Agent Mode", "Tool Permission", "Non-Workspace", "Sandbox")
panel = [" ".join(row.split()) for row in tab.text().splitlines() if any(word in row for word in words)]
tab.close()
last = None
for row in tab.rows():
    body = row["payload"]
    if row["event"] == "statusline":
        now = {key: body.get(key) for key in ("agent_state", "tool_confirmation_pending", "cycle_mode")}
        if now != last:
            note(f"status line {json.dumps(now)}", row["t"])
        last = now
    else:
        more = body.get("toolCall", {}).get("name") or body.get("terminationReason") or ""
        note(f"hook {row['event']} {more} {body.get('error') or ''}".rstrip(), row["t"])
for path in (command, file):
    if path.exists():
        note(f"FILE {path.name} was written", path.stat().st_mtime)
for at, what in sorted(line):
    print(f"  {at - START:7.3f} {what}")
print("  its settings panel:", panel)
plain = CODES.sub(b"", tab.raw).decode(errors="replace")
bare = re.sub(r"\s+", "", plain)
counts = {kind: bare.count(re.sub(r"\s+", "", words)) for kind, words in QUESTIONS.items()}
print("  the file's question anywhere in the bytes of the screen:", counts["file"], "| the command's:", counts["command"])
print(f"RESULT {VERSION} | {NAME} | command asked {any('question for the command appears' in what for _, what in line)}, done {command.exists()}"
      f" | file asked {any('question for the file appears' in what for _, what in line)}, done {file.exists()}")
print("RAN TO ITS END")
