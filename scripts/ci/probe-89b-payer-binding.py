import json
from pathlib import Path
import sys


def remove_binding():
    header = Path("ui/src/core/RoleTabHeader.tsx")
    source = header.read_text(encoding="utf-8")
    old = "      const expected = named?.resolution.binding.account_id ?? expectedAccount;"
    new = "      const expected = named?.resolution.binding.account_id;"
    assert source.count(old) == 1, "Could not isolate the Replace binding"
    header.write_text(source.replace(old, new), encoding="utf-8", newline="\n")


def inspect(suite):
    for spec in suite.get("specs", []):
        for test in spec["tests"]:
            yield spec["title"], test["results"]
    for child in suite.get("suites", []):
        yield from inspect(child)


def prove_refusal():
    report = json.loads(Path("payer-binding-control.json").read_text())
    assert not report["errors"], report["errors"]
    results = [result for suite in report["suites"] for result in inspect(suite)]
    assert len(results) == 2, results
    for title, attempts in results:
        assert len(attempts) == 1, attempts
        [result] = attempts
        assert result["status"] == "failed", result
        assert any(
            "пока форма была открыта, аккаунт сменился" in error["message"]
            for error in result["errors"]
        ), result
        print(f"{title}: failed at the account-changed explanation", flush=True)


if sys.argv[1:] == ["remove-binding"]:
    remove_binding()
else:
    assert sys.argv[1:] == ["prove-refusal"], sys.argv
    prove_refusal()
