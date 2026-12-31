"""ADE-1223 vendor-only Linux fixture. All traffic stays in the carrier's loopback namespace."""

import codecs
import contextlib
import fcntl
import http.client
import http.server
import itertools
import json
import os
from pathlib import Path
import pty
import select
import shlex
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

import pyte
import websocket

WAIT = 15
QUIET = 1
SEED = "ADE1223 seed from person"
MAIL = "adehq has two letters waiting (fixture-letter-1 and fixture-letter-2). Read the inbox."
DRAFT = "ADE1223 leftRIGHT"
EDITED = "ADE1223 left_cursor_RIGHT"
PERSON = "ADE1223 exact message from person"
RACE = "ADE1223 racing message from person"
ANSWER = "Loopback fixture reply"
TRUST = "Trust all and continue"
HOOKS_READY = b"\x1b]7501;state=blocked:app=codex:kind=permission:id=startup/hooks"
COLS, ROWS = 120, 36


def until(what, look, tick=time.sleep):
    end = time.monotonic() + WAIT
    while time.monotonic() < end:
        value = look()
        if value:
            return value
        tick(0.04)
    raise AssertionError(f"timed out waiting for {what}")


class Provider(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Model)
        self.calls = []
        self.lock = threading.Lock()

    def snapshot(self):
        with self.lock:
            return self.calls.copy()


class Model(http.server.BaseHTTPRequestHandler):
    def setup(self):
        self.request.settimeout(5)
        super().setup()

    def log_message(self, *_args):
        pass

    def do_POST(self):
        arrived = time.monotonic()
        assert self.path == "/v1/responses", self.path
        assert not self.headers.get("Content-Encoding"), "unexpected request compression"
        size = int(self.headers["Content-Length"])
        assert 0 < size <= 2_000_000, size
        body = json.loads(self.rfile.read(size))
        with self.server.lock:
            self.server.calls.append((arrived, body))
            number = len(self.server.calls)
        # This provider is reachable only inside the probe namespace. Its client
        # runs with a scratch home and synthetic input. Log the JSON body alone.
        if number == 2:
            print("second synthetic provider request headers " + json.dumps({
                name: value if name.lower() in {"content-type", "content-length", "user-agent",
                                               "accept", "host", "originator"}
                else "[omitted]"
                for name, value in self.headers.items()
            }))
            print("second synthetic provider request body " + json.dumps(body))
        title = seed_title_request(body)
        reply = json.dumps({"title": "Seed wake probe"}) if title else ANSWER
        if title:
            print(f"provider request {number} asks for an automatic thread title"
                  " (synthetic usage: 1 input + 1 output token)")
        response_id = f"response-{number}"
        item = {
            "type": "message", "role": "assistant", "id": f"message-{number}",
            "content": [{"type": "output_text", "text": reply}],
        }
        events = [
            {"type": "response.created", "response": {"id": response_id}},
            {"type": "response.output_item.done", "item": item},
            {"type": "response.completed", "response": {
                "id": response_id,
                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2,
                          "input_tokens_details": None, "output_tokens_details": None},
            }},
        ]
        data = "".join(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n"
                       for event in events).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def input_text(body, role=None):
    return [part.get("text")
            for item in body["input"] if item.get("type") == "message"
            and (role is None or item["role"] == role)
            for part in item["content"] if part.get("type") == "input_text"]


def seed_title_request(body):
    schema = ((body.get("text") or {}).get("format") or {}).get("schema") or {}
    return schema.get("required") == ["title"] and any(
        text.startswith("Generate a concise, single-line task title")
        and text.endswith(f"\n\nUser prompt:\n{SEED}")
        for text in input_text(body, "user")
    )


def exact(call, expected):
    texts = input_text(call[1], "user")
    assert texts and texts[-1] == expected and texts.count(expected) == 1, texts


def absent(call, *texts):
    actual = "\n".join(input_text(call[1]))
    assert all(text not in actual for text in texts), actual


class Terminal:
    def __init__(self, argv, cwd, env):
        self.screen = pyte.Screen(COLS, ROWS)
        self.stream = pyte.Stream(self.screen)
        self.decoder = codecs.getincrementaldecoder("utf-8")(errors="replace")
        self.raw = bytearray()
        # Start the terminal before the provider starts its serving thread.
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            try:
                fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
                os.chdir(cwd)
                os.execve(argv[0], argv, env)
            finally:
                os._exit(127)
        os.set_blocking(self.fd, False)

    def pump(self, delay):
        readable, _, _ = select.select([self.fd], [], [], delay)
        if readable:
            chunk = os.read(self.fd, 65_536)
            assert chunk, "vendor TUI closed the PTY"
            self.raw.extend(chunk)
            self.stream.feed(self.decoder.decode(chunk))

    def write(self, data):
        raw = data.encode() if isinstance(data, str) else data
        _, writable, _ = select.select([], [self.fd], [], 2)
        assert writable and os.write(self.fd, raw) == len(raw), "incomplete PTY write"

    def paste(self, text):
        # Explicit paste clears Codex's burst detector before a separate Enter.
        self.write(f"\x1b[200~{text}\x1b[201~")

    def view(self):
        return "\n".join(line.rstrip() for line in self.screen.display).strip("\n")

    def composer(self):
        return self.screen.display[self.screen.cursor.y].strip()

    def close(self):
        os.close(self.fd)
        for sig in (signal.SIGHUP, signal.SIGKILL):
            try:
                os.kill(self.pid, sig)
            except ProcessLookupError:
                pass
            end = time.monotonic() + 1
            while time.monotonic() < end:
                if os.waitpid(self.pid, os.WNOHANG)[0]:
                    return
                time.sleep(0.02)
        raise AssertionError(f"TUI {self.pid} did not exit")


def read_http(stream):
    with stream.makefile("rb") as request:
        assert request.readline(1024).startswith(b"POST /stop HTTP/"), "wrong hook request"
        headers = http.client.parse_headers(request)
        length = int(headers["Content-Length"])
        assert 0 < length < 65_536, length
        return json.loads(request.read(length))


class Stop:
    def __init__(self, stream):
        self.stream = stream
        stream.settimeout(3)
        self.body = read_http(stream)
        assert self.body["hook_event_name"] == "Stop", self.body
        print(f"Stop arrived session={self.body['session_id']} turn={self.body['turn_id']} "
              f"continuation={self.body['stop_hook_active']}")

    def release(self, reason=None):
        output = {"decision": "block", "reason": reason} if reason else {}
        body = json.dumps(output).encode()
        self.stream.sendall(f"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
                            f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode()
                            + body)
        self.stream.shutdown(socket.SHUT_WR)
        assert self.stream.recv(1) == b"", "Stop client did not disconnect"
        self.stream.close()


class Rpc:
    def __init__(self, path):
        stream = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        stream.settimeout(2)
        with contextlib.ExitStack() as stack:
            stack.callback(stream.close)
            stream.connect(str(path))
            self.ws = websocket.create_connection(
                "ws://localhost/", socket=stream, timeout=2, suppress_origin=True
            )
            stack.pop_all()
        self.ids = itertools.count(1)
        self.call("initialize", {
            "clientInfo": {"name": "ade-wake-probe", "version": "1"},
            "capabilities": {"experimentalApi": True},
        })
        self.send({"method": "initialized"})

    def send(self, value):
        self.ws.send(json.dumps({"jsonrpc": "2.0", **value}))

    def begin(self, method, params):
        request_id = next(self.ids)
        self.send({"id": request_id, "method": method, "params": params})
        return request_id

    def result(self, request_id):
        end = time.monotonic() + WAIT
        while time.monotonic() < end:
            try:
                row = json.loads(self.ws.recv())
            except websocket.WebSocketTimeoutException:
                continue
            if row.get("id") == request_id:
                assert "error" not in row, row
                return row["result"]
        raise AssertionError(f"app server did not answer request {request_id}")

    def call(self, method, params):
        return self.result(self.begin(method, params))

    def enqueue(self, thread):
        return self.begin("thread/queue/add", {
            "threadId": thread,
            "input": [{"type": "text", "text": MAIL}],
            "clientUserMessageId": "ade1223-two-letter-batch",
        })

    def close(self):
        self.ws.close(timeout=1)


class Scene:
    def __init__(self, root, vendor, held, cleanup):
        self.held, self.cleanup = held, cleanup
        self.home = root / "home"
        self.home.mkdir()
        cwd = root / "work"
        cwd.mkdir()
        self.provider = cleanup.enter_context(Provider())
        url = f"http://127.0.0.1:{self.provider.server_port}/v1"
        (self.home / "config.toml").write_text(f"""
model = "gpt-6-sol"
model_provider = "standin"
check_for_update_on_startup = false
approval_policy = "never"
sandbox_mode = "read-only"
[model_providers.standin]
name = "standin"
base_url = "{url}"
wire_api = "responses"
requires_openai_auth = false
request_max_retries = 0
stream_max_retries = 0
[projects.{json.dumps(str(cwd))}]
trust_level = "trusted"
""")
        env = {
            "HOME": str(self.home), "CODEX_HOME": str(self.home), "PATH": "/usr/bin:/bin",
            "TERM": "xterm-256color", "LANG": "C.UTF-8", "TMPDIR": str(root),
        }
        args = [vendor, "--no-alt-screen"]
        if held:
            self.listener = cleanup.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
            path = root / "stop.sock"
            self.listener.bind(str(path))
            self.listener.listen(4)
            self.listener.setblocking(False)
            command = shlex.join([
                "/usr/bin/curl", "--silent", "--show-error", "--fail", "--max-time", "45",
                "--unix-socket", str(path), "-H", "Content-Type: application/json",
                "--data-binary", "@-", "http://localhost/stop",
            ])
            (self.home / "hooks.json").write_text(json.dumps({
                "hooks": {"Stop": [{"hooks": [
                    {"type": "command", "command": f"exec {command}", "timeout": 30},
                ]}]},
            }))
            args.append("--no-daemon")
        else:
            self.socket_path = root / "app.sock"
            remote = f"unix://{self.socket_path}"
            with (root / "app.log").open("wb") as log:
                server = subprocess.Popen(
                    [vendor, "app-server", "--listen", remote], cwd=cwd, env=env,
                    stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                )
            cleanup.callback(self.stop_server, server)
            until("vendor app-server socket", self.socket_path.exists)
            args.extend(["--remote", remote])
        self.terminal = Terminal(args, cwd, env)
        cleanup.callback(self.terminal.close)
        worker = threading.Thread(target=self.provider.serve_forever, daemon=True)
        worker.start()
        cleanup.callback(self.provider.shutdown)

    @staticmethod
    def stop_server(server):
        if server.poll() is None:
            server.terminate()
            try:
                server.wait(timeout=2)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait(timeout=2)

    def wait(self, label, predicate):
        return until(label, predicate, self.terminal.pump)

    def start(self):
        terminal = self.terminal
        if self.held:
            # Codex draws the dialog before discarding typeahead. Its blocked
            # record comes from the input loop after that drain.
            self.wait("interactive review of the new Stop hook",
                      lambda: HOOKS_READY in terminal.raw and TRUST in terminal.view())
            print(terminal.view())
            terminal.write("2")
            deadline = time.monotonic() + 1
            while time.monotonic() < deadline:
                terminal.pump(min(0.04, max(0, deadline - time.monotonic())))
            selected = next((line.strip() for line in terminal.view().splitlines()
                             if line.lstrip().startswith("›") and TRUST in line), None)
            assert selected, "Trust all must be selected before Enter"
            print(f"confirmed Trust all row before Enter: {selected}")
            terminal.write("\r")
            self.wait("hook review has cleared", lambda: TRUST not in terminal.view())
        self.wait("vendor composer", lambda: terminal.composer().startswith("›"))
        terminal.paste(SEED)
        self.wait("seed in composer", lambda: SEED in terminal.composer())
        terminal.write("\r")
        self.live_thread = self.thread()
        exact(self.request(1), SEED)

    def observed_requests(self):
        turns, titles = [], []
        for number, call in enumerate(self.provider.snapshot(), 1):
            body = call[1]
            metadata = body.get("client_metadata") or {}
            thread, turn = metadata.get("thread_id"), metadata.get("turn_id")
            assert thread and turn, f"provider request {number} has no thread/turn identity"
            if thread == self.live_thread:
                assert input_text(body, "user"), f"request {number} has no user input"
                turns.append(call)
            else:
                assert seed_title_request(body), (
                    f"provider request {number} for unexpected thread {thread}, turn {turn}"
                )
                titles.append(number)
        return turns, titles

    def request(self, number):
        def received():
            calls, _ = self.observed_requests()
            return calls[number - 1] if len(calls) >= number else None
        return self.wait(f"live-thread provider request {number}", received)

    def quiet(self, requests):
        _, titles_before = self.observed_requests()
        end = time.monotonic() + QUIET
        while time.monotonic() < end:
            self.terminal.pump(0.04)
            calls, titles = self.observed_requests()
            assert len(calls) == requests, (
                f"expected {requests} live-thread calls, got {len(calls)}"
            )
            if self.held:
                assert not select.select([self.listener], [], [], 0)[0], "unexpected new Stop"
        print(f"quiet window {QUIET}s, live-thread request total={requests}, "
              f"title calls seen so far={titles}, new during window={titles[len(titles_before):]}")
        if len(titles) > max(1, len(titles_before)):
            print(f"FINDING: automatic title sampling repeated during the quiet window: {titles}")

    def records(self):
        paths = list((self.home / "sessions").rglob("rollout-*.jsonl"))
        if not paths:
            return []
        assert len(paths) == 1, "a different vendor session was created"
        return [json.loads(line) for line in paths[0].read_text().splitlines(keepends=True)
                if line.endswith("\n")]

    def thread(self):
        return self.wait("vendor thread ID", lambda: next(
            (row["payload"]["id"] for row in self.records() if row["type"] == "session_meta"), None
        ))

    def completed(self):
        return [row["payload"] for row in self.records()
                if row["type"] == "event_msg" and row["payload"]["type"] == "task_complete"]

    def done(self, count):
        self.wait(f"{count} finished vendor turns", lambda: len(self.completed()) >= count)
        rows = self.completed()
        assert len(rows) == count, rows
        assert not any(row.get("error") for row in rows), rows
        ids = [row["turn_id"] for row in rows]
        assert len(set(ids)) == count, ids
        print(f"turns completed: {ids}")
        return rows

    def delivered(self, text):
        messages = [row["payload"]["message"] for row in self.records()
                    if row["type"] == "event_msg" and row["payload"]["type"] == "user_message"]
        assert messages.count(text) == 1, messages

    def stop(self):
        def connected():
            if select.select([self.listener], [], [], 0)[0]:
                stream, _ = self.listener.accept()
                self.cleanup.enter_context(stream)
                return Stop(stream)
            return None
        return self.wait("held Stop hook connection", connected)

    def draft(self):
        term = self.terminal
        term.paste(DRAFT)
        self.wait("exact unsubmitted text", lambda: term.composer() == f"› {DRAFT}")
        at_end = term.screen.cursor.x
        term.write(b"\x1b[D" * len("RIGHT"))
        self.wait("cursor inside draft", lambda: term.screen.cursor.x == at_end - len("RIGHT"))

    def send_preserved_draft(self, number, cursor):
        term = self.terminal
        self.wait("intact text and cursor after mail", lambda:
                  term.composer() == f"› {DRAFT}" and term.screen.cursor.x == cursor)
        term.paste("_cursor_")
        self.wait("cursor insertion in preserved draft", lambda: term.composer() == f"› {EDITED}")
        term.write("\r")
        exact(self.request(number), EDITED)


def queue(scene, race):
    term = scene.terminal
    scene.done(1)
    thread = scene.thread()
    rpc = Rpc(scene.socket_path)
    scene.cleanup.callback(rpc.close)
    scene.quiet(1)
    if race:
        term.paste(RACE)
        scene.wait("racing draft in composer", lambda: RACE in term.composer())
        pending = rpc.enqueue(thread)
        term.write("\r")
        queued = rpc.result(pending)["queuedSubmission"]
        assert queued["clientUserMessageId"] == "ade1223-two-letter-batch", queued
        calls = [scene.request(2), scene.request(3)]
        latest = [input_text(call[1], "user")[-1] for call in calls]
        assert sorted(latest) == sorted([MAIL, RACE]), latest
        for call in calls:
            exact(call, input_text(call[1], "user")[-1])
        scene.wait("queue race thread is idle", lambda: rpc.call(
            "thread/read", {"threadId": thread}
        )["thread"]["status"]["type"] == "idle")
        scene.quiet(3)
        scene.delivered(RACE)
        count = len(scene.completed())
        assert count in (2, 3), count
        scene.done(count)
    else:
        # Recall a real sent line, then clear it and leave a fresh editable draft.
        term.write(b"\x1b[A")
        scene.wait("seed recalled into composer", lambda: SEED in term.composer())
        term.write(b"\x15")
        scene.wait("recalled line cleared", lambda: SEED not in term.composer())
        scene.draft()
        cursor = term.screen.cursor.x
        scene.quiet(1)
        queued = rpc.result(rpc.enqueue(thread))["queuedSubmission"]
        assert queued["clientUserMessageId"] == "ade1223-two-letter-batch", queued
        call = scene.request(2)
        exact(call, MAIL)
        absent(call, DRAFT, EDITED)
        scene.done(2)
        scene.quiet(2)
        scene.send_preserved_draft(3, cursor)
        scene.done(3)
        scene.quiet(3)
        scene.delivered(EDITED)
    assert rpc.call("thread/queue/list", {"threadId": thread})["data"] == []
    assert scene.thread() == thread
    scene.delivered(MAIL)
    print(f"one batch {queued['id']} delivered on live thread {thread}")


def held_stop(scene, case):
    term = scene.terminal
    waiting = scene.stop()
    assert waiting.body["stop_hook_active"] is False
    assert waiting.body["session_id"] == scene.thread()
    assert not scene.completed(), "turn ended before held Stop was released"
    scene.quiet(1)
    print("TUI while Stop is held\n" + term.view())
    if case == "stop-mail":
        scene.draft()
        cursor = term.screen.cursor.x
        scene.quiet(1)
        waiting.release(MAIL)
        call = scene.request(2)
        text = "\n".join(input_text(call[1]))
        assert text.count(MAIL) == 1, text
        absent(call, DRAFT, EDITED)
        continued = scene.stop()
        assert continued.body["stop_hook_active"] is True
        assert continued.body["turn_id"] == waiting.body["turn_id"]
        continued.release()
        assert scene.done(1)[0]["turn_id"] == waiting.body["turn_id"]
        scene.quiet(2)
        scene.send_preserved_draft(3, cursor)
        next_stop = scene.stop()
        assert next_stop.body["turn_id"] != waiting.body["turn_id"]
        next_stop.release()
        scene.done(2)
        scene.quiet(3)
        scene.delivered(EDITED)
    elif case == "stop-submit":
        term.paste(PERSON)
        scene.wait("exact person input in composer", lambda: PERSON in term.composer())
        enter = time.monotonic()
        term.write("\r")
        released = time.monotonic()
        waiting.release()
        call = scene.request(2)
        print(f"Enter to person message at provider: {(call[0] - enter) * 1000:.1f} ms, "
              f"Enter to release start: {(released - enter) * 1000:.1f} ms")
        assert call[0] >= released, "person submitted before the stand-in released Stop"
        exact(call, PERSON)
        absent(call, MAIL)
        after_submit = scene.stop()
        after_submit.release()
        turn_ids = {waiting.body["turn_id"], after_submit.body["turn_id"]}
        assert {row["turn_id"] for row in scene.done(len(turn_ids))} == turn_ids
        scene.quiet(2)
        scene.delivered(PERSON)
    else:
        term.paste("/status")
        scene.wait("local status menu selection",
                   lambda: "show current session configuration and token usage" in term.view())
        term.write("\r")
        waiting.release()
        scene.wait("local status card after Enter",
                   lambda: "Directory:" in term.view() and "Permissions:" in term.view())
        assert scene.done(1)[0]["turn_id"] == waiting.body["turn_id"]
        scene.quiet(1)
        assert not any(row["payload"].get("message") == "/status" for row in scene.records())
    print("TUI after Stop settled\n" + term.view())


def main(case, vendor):
    print(f"VENDOR ONLY | {case} | {vendor}")
    with tempfile.TemporaryDirectory(prefix="wake-") as scratch, contextlib.ExitStack() as cleanup:
        root = Path(scratch)
        scene = None
        try:
            scene = Scene(root, vendor, case.startswith("stop-"), cleanup)
            scene.start()
            if case in {"queue", "queue-race"}:
                queue(scene, race=case == "queue-race")
            else:
                assert case in {"stop-mail", "stop-submit", "stop-menu"}, case
                held_stop(scene, case)
            calls, titles = scene.observed_requests()
            print(f"provider total: {len(calls)} live-thread calls, {len(titles)} automatic "
                  f"title calls; title usage (synthetic): {len(titles)} input + {len(titles)} output")
            if len(titles) > 1:
                print(f"FINDING: automatic title sampling repeated in this case: {titles}")
        except BaseException:
            if scene is not None:
                print("failed TUI screen\n" + scene.terminal.view())
                print("raw TUI receipt (escaped)", bytes(scene.terminal.raw))
                print("provider request count", len(scene.provider.snapshot()))
            log = root / "app.log"
            if log.is_file():
                print("vendor app-server log\n" + log.read_text(errors="replace"))
            raise


if __name__ == "__main__":
    main(*sys.argv[1:])
