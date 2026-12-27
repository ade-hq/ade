"""Capture two synthetic turns, then a third turn in the same agy conversation."""
import errno
import fcntl
import http.server
import json
import os
import pathlib
import pty
import re
import select
import signal
import struct
import sys
import tempfile
import termios
import threading
import time
import uuid

from capture import Gemini as Protocol

ROWS, COLS = 54, 294
PROMPTS = {
    "first": "Render the first synthetic archive.",
    "second": "Render the second synthetic archive.",
    "resumed": "Render the resumed right edge demonstration.",
}
DONE = {turn: f"Finished synthetic {turn} answer." for turn in PROMPTS}


def pieces(turn):
    if turn == "resumed":
        payload = "abcdefghijklmnopqrstuvwxyz0123456789" * 9
        for block in range(8):
            yield f"\n[Example {block}](https://example.org/{block}) Warning.\n\n```text\n"
            for row in range(14):
                label = f"Resumed {block}-{row:02d} "
                line = label + payload[: 287 + row % 13 - len(label)] + "\n"
                for index in range(0, len(line), 55):
                    yield line[index:index + 55]
            yield "```\n\n"
        # Cross the default history limit without sending a second wide answer.
        for block in range(60):
            lines = "".join(f"Retained diagnostic row {block * 18 + row:04d}\n" for row in range(18))
            yield f"\n```text\n{lines}```\n"
    else:
        yield "\n```text\n"
        for row in range(118):
            yield f"Synthetic {turn} archive row {row:03d}.\n"
        yield "```\n\n"
    yield f"\n{DONE[turn]}\n"


class Gemini(Protocol):
    started = {}
    finished = {}
    carried = {}

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path.split("?", 1)[0].endswith(":countTokens"):
            body = b'{"totalTokens": 12}'
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if ":streamGenerateContent" not in self.path:
            self.send_error(404)
            return
        contents = request.get("contents", [])
        texts = [
            part.get("text", "")
            for message in contents
            if message.get("role") == "user"
            for part in message.get("parts", [])
        ]
        turn = next((
            key
            for part in reversed(texts)
            for key, prompt in PROMPTS.items()
            if prompt in part
        ), None)
        is_model_turn = turn is not None and "run_command" in json.dumps(request.get("tools", []))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        if not is_model_turn:
            self.event("Synthetic archive", True)
            return
        if turn in self.started:
            # A title call or retry must not silently duplicate a long answer.
            self.event(DONE[turn], True)
            return
        self.started[turn] = time.monotonic()
        model_parts = [
            part.get("text", "")
            for message in contents
            if message.get("role") == "model"
            for part in message.get("parts", [])
        ]
        self.carried[turn] = [key for key in ("first", "second") if any(DONE[key] in p for p in model_parts)]
        for piece in pieces(turn):
            self.event(piece, False)
            time.sleep(0.024 if turn == "resumed" else 0.018)
        self.event("", True)
        self.finished[turn] = time.monotonic()


def capture(binary, work, env, output, entry, conversation=None):
    output.mkdir(parents=True, exist_ok=True)
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(work)
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        args = [binary]
        if conversation is None:
            args += [f"--prompt-interactive={PROMPTS[entry]}"]
        else:
            args += ["--conversation", conversation]
        os.execve(binary, args, env)

    data = bytearray()
    reads = []
    started = time.monotonic()
    last_read = started
    exit_status = None
    sent = set()
    queries = b""
    sizes = []
    input_at = {}
    deadline = started + 115
    answers = {
        b"\x1b[5n": b"\x1b[0n",
        b"\x1b[6n": b"\x1b[1;1R",
        b"\x1b[c": b"\x1b[?1;2c",
        b"\x1b[>c": b"\x1b[>0;0;0c",
        b"\x1b[?2026$p": b"\x1b[?2026;2$y",
    }

    def send(label, value):
        input_at[label] = len(data)
        os.write(fd, value)
        if not value.endswith(b"\r"):
            time.sleep(0.18)
            os.write(fd, b"\r")
        sent.add(label)

    last_turn = "resumed" if conversation else "second"
    try:
        while time.monotonic() < deadline:
            now = time.monotonic()
            last_finished = Gemini.finished.get(last_turn)
            first_finished = Gemini.finished.get("first")
            if last_finished and now - last_finished > 3 and now - last_read > 0.65:
                break
            if (
                not conversation
                and first_finished
                and "second" not in sent
                and now - first_finished > 2
                and now - last_read > 0.35
            ):
                send("second", PROMPTS["second"].encode())
            if (
                conversation
                and "resumed" not in sent
                and now - started > 3
                and now - last_read > 0.4
            ):
                send("resumed", PROMPTS["resumed"].encode())
            if not conversation and not Gemini.started and "enter" not in sent and now - started > 7:
                send("enter", b"\r")
            if not select.select([fd], [], [], 0.05)[0]:
                continue
            try:
                chunk = os.read(fd, 65536)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                break
            if not chunk:
                break
            last_read = time.monotonic()
            data.extend(chunk)
            reads.append({"end": len(data), "ms": round((last_read - started) * 1000)})
            size = struct.unpack("HHHH", fcntl.ioctl(fd, termios.TIOCGWINSZ, bytes(8)))[:2]
            if not sizes or sizes[-1]["size"] != size:
                sizes.append({"end": len(data), "size": size})
            combined = queries + chunk
            for question, answer in answers.items():
                if any(m.end() > len(queries) for m in re.finditer(re.escape(question), combined)):
                    os.write(fd, answer)
            queries = combined[-20:]
    finally:
        # Same isolation and stop sequence as the two prior captures.
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        os.close(fd)
        for _ in range(50):
            reaped, status = os.waitpid(pid, os.WNOHANG)
            if reaped == pid:
                exit_status = status
                break
            time.sleep(0.04)
        if exit_status is None:
            os.kill(pid, signal.SIGKILL)
            _, exit_status = os.waitpid(pid, 0)
        (output / "antigravity-stream.bin").write_bytes(data)
        (output / "frames.json").write_text(json.dumps(reads))
        result = {
            "capture": entry,
            "bytes": len(data),
            "syncEnds": data.count(b"\x1b[?2026l"),
            "cbt": len(re.findall(rb"\x1b\[[0-9]*Z", data)),
            "reads": len(reads),
            "inputAt": input_at,
            "sizes": sizes,
            "started": list(Gemini.started),
            "finished": list(Gemini.finished),
            "carried": Gemini.carried,
            "lastAnswerOnScreen": DONE[last_turn].encode() in data,
            "processStatus": exit_status,
        }
        (output / "counts.json").write_text(json.dumps(result))
        print(json.dumps(result), flush=True)
    if last_turn not in Gemini.finished or not data or [s["size"] for s in sizes] != [(ROWS, COLS)]:
        raise SystemExit(f"Missing completed {last_turn} turn or fixed PTY size")
    return result


def find_conversation(home):
    # The transcript is the client's own synthetic output. Record only whether
    # it contains both markers. Keep the ID and client home off the artifact.
    candidates = []
    files = list(home.glob("**/brain/*/.system_generated/logs/transcript.jsonl"))
    for transcript in files:
        contents = transcript.read_bytes()
        if all(DONE[turn].encode() in contents for turn in ("first", "second")):
            candidate = transcript.parents[2].name
            uuid.UUID(candidate)
            candidates.append(candidate)
    print(json.dumps({"transcriptFiles": len(files), "matchingConversation": len(candidates)}), flush=True)
    if len(candidates) != 1:
        raise SystemExit("Missing a unique saved agy conversation carrying both synthetic turns")
    return candidates[0]


def main():
    binary, output, scratch = sys.argv[1:]
    output, scratch = pathlib.Path(output), pathlib.Path(scratch)
    scratch.mkdir(parents=True)
    with tempfile.TemporaryDirectory(dir=scratch) as root:
        home, work = pathlib.Path(root) / "home", pathlib.Path(root) / "workspace"
        work.mkdir()
        config = home / ".gemini" / "antigravity-cli"
        (config / "cache").mkdir(parents=True)
        (config / "settings.json").write_text(json.dumps({
            "modelProvider": "gemini", "colorScheme": "dark", "toolPermission": "request-review",
        }))
        (config / "cache" / "onboarding.json").write_text(json.dumps({
            "consumerOnboardingComplete": True, "enterpriseOnboardingComplete": False,
            "onboardingComplete": True,
        }))
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Gemini) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            env = {
                "HOME": str(home), "PATH": os.environ["PATH"], "LANG": "C.UTF-8",
                "TERM": "xterm-256color", "COLORTERM": "truecolor",
                "GOOGLE_GEMINI_BASE_URL": f"http://127.0.0.1:{server.server_port}",
                "GEMINI_API_KEY": "not-a-key", "AGY_CLI_DISABLE_AUTO_UPDATE": "true",
            }
            try:
                capture(binary, work, env, output / "archive", "first")
                conversation = find_conversation(home)
                capture(binary, work, env, output / "resumed", "resumed", conversation)
                if Gemini.carried.get("resumed") != ["first", "second"]:
                    raise SystemExit("The resumed model request lacks both earlier answers")
            finally:
                server.shutdown()


if __name__ == "__main__":
    main()
