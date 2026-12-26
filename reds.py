"""Each new case without its part of the change: it has to be red, on its own assertion."""
import re, subprocess, sys
C = "ui/src/core/WorktreeCleanup.tsx"; T = "ui/src/core/worktree-table.ts"; P = "ui/src/core/WorktreePanel.tsx"
HALVES = {
    "unit": [
        ("the sweep goes on", [(T, "() => here && core.terminalClient() === client", "() => here || !here")], "worktree-table.test.ts", 2),
        ("the answer that comes last counts", [(C, "?? whole) > mine;", "?? whole) > mine && mine < 0;")], "cleanup-order.test.ts", 2),
        ("an earlier connection's answer counts", [(C, "if (props.core.terminalClient() !== client) return judge(id);", "")], "cleanup-order.test.ts", 1),
    ],
    "chromium": [
        ("three go, one of them the folder that became free", [(C, "const picked = chosen();", "const picked = [...removable().filter((row) => !ticked(row) && cleanup.ticked(row)).slice(0, 1), ...chosen().slice(1)];")], "comes in unticked", 1),
    ],
    "webkit": [
        ("«and N more» leaves the focus", [(C, 'list?.querySelectorAll("button").item(LINKED).focus()', "undefined")], "keeps the focus on the block", 1),
        ("the cancel looks only for its button", [(C, "                  : summary\n", "                  : undefined\n")], "keeps the focus on the block", 1),
        ("no branch by ear", [(P, "    return again;\n", "    return new Set<string>();\n")], "is told by ear", 1),
    ],
}
kind = sys.argv[1]; bad = 0
for name, edits, case, expected in HALVES[kind]:
    subprocess.run(["git", "checkout", "-q", "--", "ui/src"], check=True)
    for path, old, new in edits:
        text = open(path).read()
        assert text.count(old) == 1, (name, path, text.count(old))
        open(path, "w").write(text.replace(old, new))
    print("=== RED HALF:", name, flush=True)
    subprocess.run(["git", "diff", "-U0", "--", "ui/src"], check=True)
    if kind == "unit":
        cmd = ["bun", "run", "test:ui", case]
    else:
        subprocess.run(["bun", "run", "build"], check=True, stdout=subprocess.DEVNULL)
        cmd = ["bun", "run", "e2e:browser", "--reporter=list", "--workers=2", f"--project={kind}", "worktree-cleanup.spec.ts", "--grep", f"\"{case}\""]
        cmd = ["bash", "-c", " ".join(cmd)]
    done = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    out = re.sub(r"\x1b\[[0-9;]*m", "", done.stdout)
    # The assertion that fell, with its place, then the count.
    lines = out.split("\n")
    at = [n for n, line in enumerate(lines) if re.search(r"(AssertionError|Error): ", line)]
    shown = sorted({n for start in at for n in range(max(0, start - 3), min(len(lines), start + 28))})
    print("\n".join(lines[n] for n in shown)[:9000] or out[-6000:], flush=True)
    print("\n".join(lines[-12:]), flush=True)
    found = re.search(r"Tests +(\d+) failed" if kind == "unit" else r"^ +(\d+) failed", out, re.M)
    failed = int(found.group(1)) if found else 0
    print(f"=== {name}: {failed} red, {expected} expected", flush=True)
    bad += failed != expected
subprocess.run(["git", "checkout", "-q", "--", "ui/src"], check=True)
sys.exit(bad)
