"""Takes one part of the change away at a time; its case must fail on its own assertion."""
import re, subprocess, sys
R, T = "ui/src/core/CoreRoster.tsx", "ui/src/core/roster-tree.ts"
parts = [
    ("the client's mark may be cut", 'stopped without handing its task in', 'chromium', 'ui/src/team/team.css', '  min-inline-size: var(--client-mark-size, 1.25rem);\n', '', 'deaf-mark.spec.ts'),
    ("the client's mark may be cut, WebKit", 'stopped without handing its task in', 'webkit', 'ui/src/team/team.css', '  min-inline-size: var(--client-mark-size, 1.25rem);\n', '', 'deaf-mark.spec.ts'),
]
parts = [part for part in parts if part[1] in (sys.argv[1:] or [part[1]])]
assert parts
bad = 0
for name, case, engine, path, old, new, *spec in parts:
    text = open(path).read()
    if old not in text:
        print(f"## {name}: the text is not there once"); bad = 1; continue
    open(path, "w").write(text.replace(old, new))
    print("\n".join(l for l in __import__("difflib").unified_diff(text.split("\n"), text.replace(old, new).split("\n"), lineterm="", n=0) if l[:1] in "+-")[:600])
    build = subprocess.run(["node", "node_modules/vite/bin/vite.js", "build", "--config", "ui/vite.config.ts"], capture_output=True, text=True)
    run = subprocess.run(["bun", "run", "e2e:browser", "--reporter=line", f"--project={engine}", "-g", case, *(spec or ["agents-tree.spec.ts"])], capture_output=True, text=True)
    open(path, "w").write(text)
    out = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", run.stdout)
    red = run.returncode != 0 and re.search(r"[1-9]\d* failed", out) is not None
    bad |= not red or build.returncode != 0
    print(f"\n## {name}: build {build.returncode}, {'red' if red else 'NOT RED'}")
    at = out.find("Error:")
    print(out[at:at + 1500] if at >= 0 else out[-1800:])
    sys.stdout.flush()
sys.exit(bad)
