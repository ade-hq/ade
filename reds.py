"""Takes one part of the change away at a time; its case must fail on its own assertion."""
import re, subprocess, sys
R, T = "ui/src/core/CoreRoster.tsx", "ui/src/core/roster-tree.ts"
parts = [
    ('the badge crushes the name', 'whoever needs the person', "chromium", 'ui/src/team/team.css', '    .agent-row-line:has(.roster-launch)\n    .role-control,\n', '    .agent-row-line:has(.none)\n    .role-control,\n'),
    ('the badge stays beside the hooks', 'whoever needs the person', "chromium", 'ui/src/team/team.css', '.agent-row-line:has(:is(.unread-mail-mark, .hook-status-chip))', '.agent-row-line:has(.unread-mail-mark)'),
    ('the hooks have no room of their own', 'whoever needs the person', "chromium", 'ui/src/team/team.css', ':is(.unread-mail-mark, .deaf-mark, .hook-status-chip)\n    ) {', ':is(.unread-mail-mark, .deaf-mark)\n    ) {'),
    ('the notice is as large as a line', 'whoever needs the person', "chromium", 'ui/src/team/team.css', '  .roster-table[data-live] .roster-branch .agent-row-note .roster-launch {\n    font-size: var(--text-xs);', '  .roster-table[data-live] .roster-branch .agent-row-note .roster-launch {\n    font-size: var(--text-sm);'),
]
parts = [part for part in parts if part[1] in (sys.argv[1:] or [part[1]])]
assert parts
bad = 0
for name, case, engine, path, old, new, *spec in parts:
    text = open(path).read()
    if len(re.findall(re.escape(old), text)) != 1:
        print(f"## {name}: the text is not there once"); bad = 1; continue
    open(path, "w").write(text.replace(old, new))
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
