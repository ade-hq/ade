"""Report all compiler diagnostics and fail on any warning beyond the named base debt."""
import json
import subprocess

run = subprocess.run(
    ["cargo", "clippy", "--locked", "-p", "ade-core", "--lib", "--test",
     "linked_key_gateway", "--message-format=json"],
    stdout=subprocess.PIPE,
    encoding="utf-8",
    check=False,
)
base = {
    "field `model` is never read",
    "function `reserve` is never used",
    "function `release_unresolved` is never used",
}
failed = run.returncode != 0
for line in run.stdout.splitlines():
    event = json.loads(line)
    if event.get("reason") != "compiler-message":
        continue
    message = event["message"]
    if message["level"] not in ("warning", "error"):
        continue
    spans = [span for span in message["spans"] if span["is_primary"]]
    where = ", ".join(f'{span["file_name"]}:{span["line_start"]}' for span in spans)
    known = bool(
        message["level"] == "warning"
        and (message.get("code") or {}).get("code") == "dead_code"
        and message["message"] in base
        and spans
        and all(span["file_name"].replace("\\", "/").endswith("/store/spending.rs") for span in spans)
    )
    print(f'{message["level"]}: {message["message"]} ({where})'
          + (" [existing spending foundation]" if known else ""))
    failed |= not known
raise SystemExit(int(failed))
