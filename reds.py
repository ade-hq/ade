"""Takes one part of the change away at a time; its case must fail on its own assertion."""
import re, subprocess, sys
R, T = "ui/src/core/CoreRoster.tsx", "ui/src/core/roster-tree.ts"
parts = [
    ('the start is asked by the wrong key', 'the press goes on from a first start', 'webkit', 'ui/src/core/CoreRoster.tsx', 'props.controls.startRefusal(roleKey)', 'props.controls.startRefusal(row.key)', 'agents-tree.spec.ts'),
    ('the press stops at a role without a tab', 'the press goes on from a first start', 'webkit', 'ui/src/core/CoreRoster.tsx', '    if (!next) return;\n', '    if (!next?.terminal) return;\n', 'agents-tree.spec.ts'),
    ('the amber mark gives way to the task', 'stopped without handing its task in', 'chromium', 'ui/src/team/team.css', '    .deaf-mark[data-quiet] {\n    display: none;', '    .deaf-mark {\n    display: none;', 'deaf-mark.spec.ts'),
    ('the row does not say its role', 'an agent at its limit has started', 'chromium', 'ui/src/core/CoreRoster.tsx', '      data-role-key={props.roleKey}\n', '', 'limit-reset.spec.ts'),
    ('the notice stands beside the name at 800', 'whoever needs the person', 'chromium', 'ui/src/team/team.css', '      :has(.roster-launch),\n      :has(.roster-task)', '      :has(.none),\n      :has(.roster-task)', 'agents-tree.spec.ts'),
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
