"""A real Codex in an empty home, without sign-in: its question about launch hooks.

A model provider on this machine answers, so nothing is signed in and nothing is spent.
"""
import fcntl, http.server, json, os, pty, re, select, struct, subprocess, sys, tempfile, termios, threading, time
from pathlib import Path

import pyte

CODEX, CASE = sys.argv[1], sys.argv[2]
EVENTS = ["SessionStart", "PermissionRequest", "UserPromptSubmit"]
OSC = re.compile(rb"\x1b\]7501;([^\x07\x1b]*)")


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.send_response(404)
        self.end_headers()

    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length", 0)))
        item = {"type": "message", "role": "assistant", "id": "m1",
                "content": [{"type": "output_text", "text": "ANSWER-FROM-THE-FAKE-MODEL"}]}
        usage = {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2,
                 "input_tokens_details": None, "output_tokens_details": None}
        events = [
            {"type": "response.created", "response": {"id": "r1"}},
            {"type": "response.output_item.done", "item": item},
            {"type": "response.completed", "response": {"id": "r1", "usage": usage}},
        ]
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for event in events:
            self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=server.serve_forever, daemon=True).start()


class Home:
    def __init__(self, provider):
        self.root = Path(tempfile.mkdtemp(prefix="codex-trial-"))
        self.home = self.root / "home"
        self.codex = self.root / "codex-home"
        self.work = self.root / "work"
        for folder in (self.home, self.codex, self.work):
            folder.mkdir()
        subprocess.run(["git", "init", "-q", str(self.work)], check=True)
        self.log = self.root / "hooks.log"
        self.hook = self.root / "ade-hook"
        self.hook.write_text(f'#!/bin/sh\nprintf "%s " "$3" >> "{self.log}"\ncat >> "{self.log}"\necho >> "{self.log}"\n')
        self.hook.chmod(0o755)
        if provider:
            (self.codex / "config.toml").write_text(
                'model = "gpt-6-sol"\nmodel_provider = "fake"\ncheck_for_update_on_startup = false\n'
                '[model_providers.fake]\nname = "fake"\nwire_api = "responses"\nrequires_openai_auth = false\n'
                f'base_url = "http://127.0.0.1:{server.server_port}/v1"\n')

    def config(self):
        file = self.codex / "config.toml"
        return file.read_text() if file.exists() else "(no config.toml)"

    def hooks(self):
        return self.log.read_text() if self.log.exists() else "(no hook ran)"


class Tab:
    def __init__(self, home):
        self.start = time.monotonic()
        self.raw = b""
        self.records = []
        self.screen = pyte.Screen(110, 36)
        self.stream = pyte.ByteStream(self.screen)
        args = [CODEX]
        for event in EVENTS:
            command = f"exec '{home.hook}' --ade-hook codex_hook {event}"
            args += ["-c", f'hooks.{event}=[{{hooks=[{{type="command",command={json.dumps(command)},timeout=5}}]}}]']
        env = {"HOME": str(home.home), "CODEX_HOME": str(home.codex), "PATH": os.environ["PATH"],
               "TERM": "xterm-256color", "COLORTERM": "truecolor", "TERM_PROGRAM": "ADE", "LANG": "C.UTF-8"}
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(home.work)
            os.execve(CODEX, args, env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 36, 110, 0, 0))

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
            before = len(OSC.findall(self.raw))
            self.raw += data
            for record in OSC.findall(self.raw)[before:]:
                self.records.append((round(time.monotonic() - self.start, 1), record.decode()))
            # What a terminal answers when it is asked for its cursor, colours and kind.
            if b"\x1b[6n" in data:
                self.send("\x1b[1;1R")
            if b"\x1b[c" in data:
                self.send("\x1b[?62;22c")
            if b"\x1b]10;?" in data:
                self.send("\x1b]10;rgb:ffff/ffff/ffff\x1b\\")
            if b"\x1b]11;?" in data:
                self.send("\x1b]11;rgb:0000/0000/0000\x1b\\")
            self.stream.feed(data)
        return True

    def send(self, text):
        os.write(self.fd, text.encode())

    def text(self):
        return "\n".join(line.rstrip() for line in self.screen.display if line.strip())

    def until(self, *words, seconds=20):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if not self.pump(0.3):
                break
            found = next((word for word in words if word in self.text()), None)
            if found:
                self.pump(0.7)
                return found
        return None

    def show(self, title):
        print(f"--- {title} (at {time.monotonic() - self.start:.1f} s)\n{self.text()}\n--- records so far: {self.records}", flush=True)

    def close(self):
        for _ in range(3):
            try:
                self.send("\x03")
            except OSError:
                break
            if not self.pump(0.6):
                break
        try:
            os.kill(self.pid, 9)
        except ProcessLookupError:
            pass
        os.waitpid(self.pid, 0)


QUESTION = "Hooks need review"
TRUST = "Trust this folder?"
READY = "Implement {feature}"


def to_question(tab):
    """Through the folder trust, if it comes, to the question about hooks or to the chat."""
    found = tab.until(QUESTION, TRUST, "OpenAI Codex", seconds=10)
    if found == TRUST:
        tab.send("\r")
        found = tab.until(QUESTION, "OpenAI Codex", seconds=8)
    print("reached:", found, flush=True)
    return found


def message(tab, home, text):
    tab.send(text)
    tab.pump(0.5)
    tab.send("\r")
    print("answer:", tab.until("ANSWER-FROM-THE-FAKE-MODEL", seconds=8))
    tab.show("after a message")
    print("hooks that ran so far:\n" + home.hooks(), flush=True)


def trust_by_command(tab, home):
    tab.send("/hooks")
    tab.pump(0.7)
    tab.send("\r")
    tab.pump(1.2)
    tab.show("/hooks")
    tab.send("t")
    tab.pump(1.2)
    tab.show("/hooks, t")
    print("config:\n" + home.config())
    tab.send("\x1b")
    tab.pump(0.5)


home = Home(provider=True)
tab = Tab(home)
to_question(tab)
if CASE == "trust-all":
    tab.send("\x1b[B")
    tab.pump(0.5)
    tab.show("second row chosen")
    tab.send("\r")
    tab.pump(1.2)
    tab.show("after Enter")
    if QUESTION in tab.text():
        tab.send("\r")
        tab.pump(1.2)
        tab.show("after a second Enter")
    print("config:\n" + home.config())
    print("hooks before the first message:\n" + home.hooks())
    message(tab, home, "Say hello")
    tab.close()
    tab = Tab(home)
    print("SECOND START reached:", to_question(tab))
    tab.show("second start")
elif CASE == "skip-then-hooks":
    tab.send("\x1b")
    tab.pump(1.5)
    tab.show("after Esc")
    print("config:\n" + home.config())
    tab.close()
    tab = Tab(home)
    print("NEXT START reached:", to_question(tab))
    tab.send("\x1b")
    tab.pump(1.5)
    trust_by_command(tab, home)
    message(tab, home, "Say hello")
elif CASE == "message-then-hooks":
    tab.send("\x1b")
    tab.pump(1.5)
    message(tab, home, "Say hello")
    trust_by_command(tab, home)
    message(tab, home, "Say more")
print("RECORDS:", tab.records)
tab.close()
