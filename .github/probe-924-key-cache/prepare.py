"""Prepare the CI-only loopback origin and the selected Codex refresh control."""

import subprocess
import sys
from pathlib import Path


def replace_once(path, old, new):
    source = path.read_text()
    if source.count(old) != 1:
        raise RuntimeError(f"unexpected source shape in {path}")
    path.write_text(source.replace(old, new))


client, mode, version = sys.argv[1:]
assert client in ("claude", "codex")
assert mode in ("default", "60s", "401")
assert client == "codex" or mode != "401"
base = Path("crates/ade-core/src/accounts")
billing = base / "billing_route.rs"
catalogue = base / "model_catalog" / ("anthropic.rs" if client == "claude" else "openai.rs")
if client == "claude":
    replace_once(billing, '"https://api.anthropic.com";', '"http://127.0.0.1:47124";')
    if version != "2.1.345":
        assert version == "2.1.358"
        pin = Path("crates/ade-core/runtime/claude-managed-version.txt")
        replace_once(pin, "2.1.345", version)
    vendor = "anthropic.com"
else:
    replace_once(billing, '"https://api.openai.com/v1".into()', '"http://127.0.0.1:47124/v1".into()')
    if mode == "60s":
        command = '                ("command".into(), command.into()),\n'
        refresh = '                ("refresh_interval_ms".into(), 60_000.into()),\n'
        replace_once(billing, command, command + refresh)
    vendor = "openai.com"

replace_once(catalogue, f'"https://api.{vendor}/v1/models"', '"http://127.0.0.1:47124/v1/models"')
expected = {str(billing), str(catalogue)}
if client == "claude" and version != "2.1.345":
    expected.add(str(pin))
changed = subprocess.check_output(["git", "diff", "--name-only"], text=True)
assert set(changed.splitlines()) == expected
subprocess.run(["git", "diff", "--check"], check=True)
print(f"{client} {mode}: two loopback addresses, default admission still tested before the fixture")
