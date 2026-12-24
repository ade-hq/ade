"""Probe, never merged: what the first start of the pinned Ollama on a Mac waits for."""

import os
import pathlib
import socket
import subprocess
import sys
import time
import urllib.request

CASE, ARCHIVE = sys.argv[1], sys.argv[2]
ROOT = pathlib.Path(os.environ["RUNNER_TEMP"]) / "ollama-probe"
PACKAGE = ROOT / "package"
RESULTS = []


def result(text):
    RESULTS.append(text)
    print("RESULT", CASE, text, flush=True)


def timed(label, command):
    begun = time.monotonic()
    done = subprocess.run(command, capture_output=True, text=True, errors="replace", env=environment(ROOT / "home-tools", 9), timeout=180)
    result(f"{label}: {time.monotonic() - begun:.2f} s, exit {done.returncode}")


def environment(home, port):
    models = home / "models"
    models.mkdir(parents=True, exist_ok=True)
    return {
        "HOME": str(home),
        "PATH": "/usr/bin:/bin",
        "OLLAMA_MODELS": str(models),
        "OLLAMA_HOST": f"127.0.0.1:{port}",
        "OLLAMA_NO_CLOUD": "1",
        "OLLAMA_DEBUG": "1",
    }


def sample_children():
    rows = subprocess.run(["ps", "-axo", "pid,etime,time,command"], capture_output=True, text=True, errors="replace").stdout.splitlines()
    for row in rows:
        if str(PACKAGE) not in row or "python" in row.lower():
            continue
        print("PROCESS", row.strip()[:300], flush=True)
        pid = row.split()[0]
        taken = subprocess.run(["sample", pid, "2"], capture_output=True, text=True, errors="replace").stdout
        print("\n".join("SAMPLE " + line[:200] for line in taken.splitlines()[:70]), flush=True)


def serve(label, home_name, sample=False):
    with socket.socket() as free:
        free.bind(("127.0.0.1", 0))
        port = free.getsockname()[1]
    log = ROOT / f"{label.replace(' ', '-')}.log"
    begun = time.monotonic()
    with log.open("wb") as out:
        child = subprocess.Popen([str(PACKAGE / "ollama"), "serve"], cwd=PACKAGE, env=environment(ROOT / home_name, port), stdout=out, stderr=out)
    spawned = time.monotonic() - begun
    written = accepted = answered = None
    while time.monotonic() - begun < 180 and child.poll() is None:
        now = time.monotonic() - begun
        if written is None and log.stat().st_size:
            written = now
        if accepted is None:
            try:
                socket.create_connection(("127.0.0.1", port), 0.2).close()
                accepted = now
            except OSError:
                pass
        if sample and now > 4:
            sample = False
            sample_children()
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/api/version", timeout=1) as reply:
                reply.read()
            answered = time.monotonic() - begun
            break
        except OSError:
            time.sleep(0.1)
    child.terminate()
    child.wait(20)
    show = lambda value: "never" if value is None else f"{value:.2f} s"
    result(f"{label}: spawn returned {spawned:.2f} s, first log line {show(written)}, port open {show(accepted)}, first answer {show(answered)}")
    print(f"=== LOG {label}", flush=True)
    print("\n".join("LOG " + line[:420] for line in log.read_text(errors="replace").splitlines()[:90]), flush=True)


ROOT.mkdir(parents=True)
PACKAGE.mkdir()
begun = time.monotonic()
subprocess.run(["tar", "-xzf", ARCHIVE, "-C", str(PACKAGE)], check=True)
result(f"unpacked with tar: {time.monotonic() - begun:.2f} s")
print("\n".join(f"FILE {path.relative_to(PACKAGE)} {path.stat().st_size}" for path in sorted(PACKAGE.rglob("*")) if path.is_file()), flush=True)

if CASE == "tools-first":
    # Running each program once lets the system check it before the server is timed.
    programs = [path for path in sorted(PACKAGE.rglob("*")) if path.is_file() and os.access(path, os.X_OK) and path.suffix not in (".dylib", ".so")]
    for program in programs:
        for turn in ("first", "second"):
            timed(f"{program.relative_to(PACKAGE)} --version, {turn}", [str(program), "--version"])
serve("serve 1", "home-a", sample=CASE == "sampled")
serve("serve 2, same home", "home-a")
serve("serve 3, new home", "home-b")

print("=== SYSTEM", flush=True)
system = subprocess.run(
    ["log", "show", "--last", "4m", "--style", "compact", "--predicate", 'process == "syspolicyd" OR process BEGINSWITH "Xprotect" OR process == "MTLCompilerService"'],
    capture_output=True, text=True, errors="replace",
).stdout.splitlines()
print(f"SYSTEM {len(system)} lines", flush=True)
print("\n".join("SYSTEM " + line[:260] for line in [row for row in system if "ollama" in row or "llama" in row or "MTLCompiler" in row][:120]), flush=True)
print("=== RESULTS", flush=True)
print("\n".join(f"RESULT {CASE} {line}" for line in RESULTS), flush=True)
