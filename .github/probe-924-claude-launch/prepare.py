"""CI-only substitutions for the isolated linked-key managed dialogue."""

from pathlib import Path
import subprocess
import sys


def replace_once(file, old, new):
    path = Path(file)
    source = path.read_text()
    assert source.count(old) == 1, file
    path.write_text(source.replace(old, new))
    return file


mode = sys.argv[1]
assert mode in ("wake", "control")
base = "crates/ade-core/src"
files = [
    replace_once(
        f"{base}/accounts/billing_route.rs",
        'const CLAUDE_ORIGIN: &str = "https://api.anthropic.com";',
        'const CLAUDE_ORIGIN: &str = "http://127.0.0.1:47124";',
    ),
    replace_once(
        f"{base}/accounts/model_catalog/anthropic.rs",
        'pub(super) const ENDPOINT: &str = "https://api.anthropic.com/v1/models";',
        'pub(super) const ENDPOINT: &str = "http://127.0.0.1:47124/v1/models";',
    ),
    replace_once(
        "crates/ade-core/runtime/claude-managed-version.txt", "2.1.345", "2.1.358",
    ),
]
if mode == "control":
    files.append(replace_once(
        f"{base}/pty/key_sign_in.rs",
        "key.replaced_at.is_some_and(|at| at > refusal.at)",
        "key.replaced_at.is_some_and(|_| false)",
    ))

actual = sorted(subprocess.check_output(["git", "diff", "--name-only"], text=True).splitlines())
assert actual == sorted(files), (actual, files)
subprocess.run(["git", "diff", "--check"], check=True)
print(f"{mode}: replaced two vendor origins with loopback; pinned the managed fixture to Claude 2.1.358")
if mode == "control":
    print("control: a committed replacement supplies no proof for lifting this key refusal")
