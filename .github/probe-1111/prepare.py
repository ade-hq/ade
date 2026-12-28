"""Compile the probe against the real launch with a loopback-only synthetic account."""
import subprocess
import sys
from pathlib import Path


def replace_once(path, before, after):
    source = path.read_bytes().decode().replace("\r\n", "\n")
    if source.count(before) != 1:
        raise SystemExit(f"unexpected carrier source shape in {path.name}")
    path.write_bytes(source.replace(before, after).encode())


version = sys.argv[1]
if version not in ("2.1.345", "2.1.358"):
    raise SystemExit("unknown Claude pin")
root = Path("crates/ade-core")
accounts = root / "src/accounts"
files = {
    accounts / "billing_route.rs": (
        'const CLAUDE_ORIGIN: &str = "https://api.anthropic.com";',
        'const CLAUDE_ORIGIN: &str = "http://127.0.0.1:47124";',
    ),
    accounts / "model_catalog/anthropic.rs": (
        '"https://api.anthropic.com/v1/models"',
        '"http://127.0.0.1:47124/v1/models"',
    ),
}
if version != "2.1.345":
    files[root / "runtime/claude-managed-version.txt"] = ("2.1.345", version)
for path, (before, after) in files.items():
    replace_once(path, before, after)
paths = subprocess.check_output(["git", "diff", "--name-only"], text=True)
if set(paths.splitlines()) != {path.as_posix() for path in files}:
    raise SystemExit("unexpected worktree change")
subprocess.run(["git", "diff", "--check"], check=True)
print("Prepared exactly two loopback origins and the selected Claude pin")
