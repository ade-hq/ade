"""Probe, never merged: how download() of package.py meets a server that answers 429."""

from concurrent.futures import ThreadPoolExecutor
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
from pathlib import Path
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
import time

BODY = b"licence text\n" * 100
SUM = hashlib.sha256(BODY).hexdigest()
# case: (package.py, 429 answers before the file, Retry-After, sha256, expected end, expected pauses)
CASES = {
    "old-4x429": ("base", 4, None, SUM, "CalledProcessError", [1, 2]),
    "new-4x429": ("head", 4, None, SUM, "file", [1, 2, 4, 8]),
    "new-retry-after-7": ("head", 2, 7, SUM, "file", [7, 7]),
    "new-retry-after-400": ("head", 99, 400, SUM, "CalledProcessError", []),
    "new-wrong-sum": ("head", 1, None, "0" * 64, "ValueError", [1]),
    "new-endless-429": ("head", 99, None, SUM, "CalledProcessError", [1, 2, 4, 8, 16, 32, 64, 128]),
}
seen = {name: [] for name in CASES}


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        name = self.path.split("/")[1]
        seen[name].append(time.monotonic())
        _, refusals, retry_after, *_ = CASES[name]
        refused = len(seen[name]) <= refusals
        body = b"429: Too Many Requests\n" if refused else BODY
        self.send_response(429 if refused else 200)
        if refused and retry_after:
            self.send_header("Retry-After", str(retry_after))
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def main():
    base, head, cert, key = map(Path, sys.argv[1:])
    sys.path.insert(0, str(head.parent))
    modules = {"base": load("package_base", base), "head": load("package_head", head)}
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    address = f"https://localhost:{server.server_port}"

    def case(name):
        which, _, _, digest, _, _ = CASES[name]
        source = {"url": f"{address}/{name}/LICENSE", "filename": "LICENSE", "sha256": digest}
        started = time.monotonic()
        with TemporaryDirectory() as directory:
            try:
                path = modules[which].download(source, Path(directory), release=True)
                end = "file" if path.read_bytes() == BODY else "wrong body"
            except (subprocess.CalledProcessError, ValueError) as error:
                end = type(error).__name__
        return end, time.monotonic() - started

    print(subprocess.run(["curl", "--version"], check=True, capture_output=True,
                         text=True).stdout.splitlines()[0])
    failed = False
    with ThreadPoolExecutor(len(CASES)) as pool:
        for name, (end, seconds) in zip(CASES, pool.map(case, CASES)):
            *_, expected_end, expected = CASES[name]
            pauses = [later - earlier for earlier, later in zip(seen[name], seen[name][1:])]
            good = (end == expected_end and len(pauses) == len(expected)
                    and all(-0.1 <= got - want < 1 for got, want in zip(pauses, expected)))
            failed |= not good
            print(f"{'ok ' if good else 'BAD'} {name}: {end} after {len(seen[name])} requests, "
                  f"{seconds:.1f} s, pauses {[round(pause, 1) for pause in pauses]}")
    try:
        head_module = modules["head"]
        head_module.download({"url": f"{address}/x/LICENSE", "filename": "LICENSE"}, Path("."),
                             supplemental=True)
        failed = True
        print("BAD an address outside the list was taken")
    except ValueError as error:
        print(f"ok  address outside the list: {error}")
    sys.exit(failed)


if __name__ == "__main__":
    main()
