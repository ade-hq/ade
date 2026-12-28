"""Take the official Messages API example and inspect the checksum-pinned client."""
import json
import mmap
from pathlib import Path
import re
import sys

directory = Path(sys.argv[1])
markdown = (directory / "rate-limits.md").read_text()
section = markdown.split("### Reaching your spend cap\n", 1)[1].split("\n### ", 1)[0]
sample = re.search(r"```json[^\n]*\n(.*?)\n```", section, re.S)
assert sample is not None and "HTTP 429" in section
reply = json.loads(sample[1])
error = reply["error"]
assert reply["type"] == "error"
assert error["type"] == "rate_limit_error"
assert error["details"]["error_code"] == "enforced_spend_limit_reached"
assert error["message"].startswith("You have reached your API usage limits:")
(directory / "spend-reply.json").write_text(json.dumps(reply))
print("Claude Platform Rate limits: official HTTP 429 example validated")

# Inspect embedded literals without executing or dumping the client. A match count
# alone cannot establish the transform to a hook. Show byte positions and nearby
# error/status terms so a concrete classifier can be distinguished from metadata.
markers = (
    b"enforced_spend_limit_reached",
    b"You have reached your API usage limits",
    b"You have reached your specified API usage limits",
    b"credit balance is too low",
)
terms = re.compile(
    rb'enforced_spend_limit_reached|rate_limit_error|billing_error|rate_limit|'
    rb'invalid_request_error|isApiErrorMessage|apiErrorStatus|StopFailure|'
    rb'\bstatus\s*[!=<>]{1,3}\s*(?:400|402|429)\b|'
    rb'\b(?:400|402|429)\s*[!=<>]{1,3}\s*\w+\.status\b'
)
with (directory / "claude").open("rb") as client, mmap.mmap(
    client.fileno(), 0, access=mmap.ACCESS_READ
) as binary:
    for index, marker in enumerate(markers):
        hits = list(re.finditer(re.escape(marker), binary, re.I))
        print(f"binary marker={index} matches={len(hits)}")
        for hit in hits[:20]:
            start = max(0, hit.start() - 500)
            nearby = [
                f"{match[0].decode()}@{start + match.start()}"
                for match in terms.finditer(binary[start:hit.end() + 500])
            ]
            print(f"binary marker={index} offset={hit.start()} nearby={','.join(nearby)}")
