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
import termios
import threading
import time


class Gemini(http.server.BaseHTTPRequestHandler):
    turns = 0
    pieces = 0
    finished = threading.Event()

    def log_message(self, *_):
        pass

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
        main = "run_command" in json.dumps(request.get("tools", []))
        if not main:
            main = any("terminal width demonstration" in part.get("text", "")
                       for message in request.get("contents", [])
                       if message.get("role") == "user"
                       for part in message.get("parts", []))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        if main:
            Gemini.turns += 1
            rows = []
            payload = "abcdefghijklmnopqrstuvwxyz0123456789" * 10
            for block in range(6):
                rows.append(
                    f"\n[Sample resource {block:02d}](https://example.org/resource/{block:02d}) "
                    "\u26a0\ufe0f Warning and \u2714\ufe0f complete.\n\n```text\n"
                )
                for number in range(12):
                    width = 280 + (block * 12 + number) % 33
                    label = f"{block:02d}-{number:02d}:"
                    rows.append(label + payload[: width - len(label)] + "\n")
                rows.append("```\n\n")
                rows.append(payload + payload + "\n")
            rows.append("\nTerminal width demonstration complete.\n")
            for row in rows:
                for offset in range(0, len(row), 29):
                    self.event(row[offset:offset + 29], False)
                    Gemini.pieces += 1
                    time.sleep(0.024)
            self.event("", True)
            Gemini.finished.set()
        else:
            self.event("Terminal width demonstration", True)

    def event(self, text, final):
        candidate = {"index": 0, "content": {"role": "model", "parts": [{"text": text}]}}
        data = {"candidates": [candidate], "modelVersion": "stand-in"}
        if final:
            candidate["finishReason"] = "STOP"
            data["usageMetadata"] = {
                "promptTokenCount": 12, "candidatesTokenCount": 1760, "totalTokenCount": 1772
            }
        self.wfile.write(b"data: " + json.dumps(data).encode() + b"\r\n\r\n")
        self.wfile.flush()


def run(binary, out, root):
    out.mkdir(parents=True, exist_ok=True)
    home = root / "home"
    work = root / "workspace"
    work.mkdir(parents=True)
    config = home / ".gemini" / "antigravity-cli"
    (config / "cache").mkdir(parents=True)
    (config / "settings.json").write_text(json.dumps({
        "modelProvider": "gemini", "colorScheme": "dark", "toolPermission": "request-review",
    }))
    (config / "cache" / "onboarding.json").write_text(json.dumps({
        "consumerOnboardingComplete": True, "enterpriseOnboardingComplete": False,
        "onboardingComplete": True,
    }))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Gemini)
    env = {
        "HOME": str(home), "PATH": os.environ["PATH"], "LANG": "C.UTF-8",
        "TERM": "xterm-256color", "COLORTERM": "truecolor",
        "GOOGLE_GEMINI_BASE_URL": "http://127.0.0.1:" + str(server.server_port),
        "GEMINI_API_KEY": "not-a-key", "AGY_CLI_DISABLE_AUTO_UPDATE": "true",
    }
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(work)
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 54, 294, 0, 0))
        os.execve(binary, [binary, "--prompt-interactive=Show the terminal width demonstration."], env)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    frames, data = [], bytearray()
    started = time.monotonic()
    finished_at = None
    last_read = started
    query_tail = b""
    sent_enter = False
    replies = {
        b"\x1b[5n": b"\x1b[0n", b"\x1b[6n": b"\x1b[1;1R",
        b"\x1b[c": b"\x1b[?1;2c", b"\x1b[>c": b"\x1b[>0;0;0c",
        b"\x1b[?2026$p": b"\x1b[?2026;2$y",
    }
    try:
        while time.monotonic() - started < 65:
            now = time.monotonic()
            if Gemini.finished.is_set() and finished_at is None:
                finished_at = now
            if finished_at is not None and now - finished_at > 4 and now - last_read > 1:
                break
            if not sent_enter and not Gemini.turns and now - started > 7:
                os.write(fd, b"\r")
                sent_enter = True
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
            frames.append({"end": len(data), "ms": round((last_read - started) * 1000)})
            combined = query_tail + chunk
            for query, answer in replies.items():
                if any(match.end() > len(query_tail)
                       for match in re.finditer(re.escape(query), combined)):
                    os.write(fd, answer)
            query_tail = combined[-20:]
    finally:
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        os.close(fd)
        os.waitpid(pid, 0)
        server.shutdown()

    (out / "antigravity-stream.bin").write_bytes(data)
    (out / "frames.json").write_text(json.dumps(frames))
    counts = {
        "bytes": len(data), "pty_reads": len(frames), "turns": Gemini.turns,
        "pieces": Gemini.pieces, "turn_complete": Gemini.finished.is_set(),
        "cbt": len(re.findall(rb"\x1b\[[0-9]*Z", data)),
        "osc8": data.count(b"\x1b]8;"),
        "sync_ends": data.count(b"\x1b[?2026l"),
        "decrqm_2027": data.count(b"\x1b[?2027$p"),
        "fe0f": data.count("\ufe0f".encode()),
    }
    (out / "counts.json").write_text(json.dumps(counts))
    print(json.dumps(counts))
    if not (counts["turn_complete"] and counts["pieces"] > 50 and b"demonstration complete" in data):
        sys.exit("The full synthetic answer was not observed in the PTY")


if __name__ == "__main__":
    run(sys.argv[1], pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3]))
