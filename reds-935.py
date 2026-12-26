"""Takes one part of the change away at a time; its case must fail on its own assertion."""
import re, subprocess, sys
P, C, S = "ui/src/core/WorktreePanel.tsx", "ui/src/core/WorktreeCleanup.tsx", "ui/src/core/worktree-table.css"
H = "ui/src/shell/hold-place.ts"
W, T = "worktree-cleanup.spec.ts", "task-folders.spec.ts"
parts = [
    ("a new reading draws the rows anew", "stays open as the person left it", "chromium", P, "keyed={(worktree) => worktree.id}", "keyed={(worktree) => worktree}", W),
    ("a new reading draws the rows anew, WebKit", "stays open as the person left it", "webkit", P, "keyed={(worktree) => worktree.id}", "keyed={(worktree) => worktree}", W),
    ("the touch area lies over the box", "stays open as the person left it", "chromium", S, "  z-index: -1;\n", "", W),
]
bad = 0
for name, case, engine, path, old, new, spec in parts:
    text = open(path).read()
    changed = text
    if text.count(old) != 1:
        print(f"## {name}: the text is not there once ({text.count(old)})"); bad = 1; continue
    else:
        changed = text.replace(old, new)
    open(path, "w").write(changed)
    print("\n".join(line for line in __import__("difflib").unified_diff(text.split("\n"), changed.split("\n"), lineterm="", n=0) if line[:1] in "+-")[:600])
    build = subprocess.run(["node", "node_modules/vite/bin/vite.js", "build", "--config", "ui/vite.config.ts"], capture_output=True, text=True)
    run = subprocess.run(["bun", "run", "e2e:browser", "--reporter=line", f"--project={engine}", "-g", case, spec], capture_output=True, text=True)
    open(path, "w").write(text)
    out = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", run.stdout)
    red = run.returncode != 0 and re.search(r"[1-9]\d* failed", out) is not None
    bad |= not red or build.returncode != 0
    print(f"\n## {name}: build {build.returncode}, {'red' if red else 'NOT RED'}")
    at = out.find("Error:")
    print(out[at:at + 1300] if at >= 0 else out[-1500:])
    sys.stdout.flush()
sys.exit(bad)
