"""Takes one part of the change away at a time; its case must fail on its own assertion."""
import re, subprocess, sys
R, T = "ui/src/core/CoreRoster.tsx", "ui/src/core/roster-tree.ts"
parts = [
    ("nobody is left in sight", "whoever needs the person", "chromium", T, "before.has(row.roleId) || needsPerson(row)", "before.has(row.roleId)"),
    ("the hooks are no reason", "whoever needs the person", "chromium", R, '}).place === "problem" ||', '}).place === "tooltip" ||'),
    ("an answered row folds away", "in a folded branch an agent", "webkit", T, "before.has(row.roleId) || needsPerson(row)", "needsPerson(row)"),
    ("the press unfolds the branch", "a press on who needs attention", "webkit", R, "    visited = next.roleId;\n", "    visited = next.roleId;\n    if (!isOpen(roleId)) toggle(roleId);\n"),
    ("nobody hears the notice", "whoever needs the person", "chromium", R, "`${nameId} ${launchId}`", "nameId"),
    ("no time is no reason", "whoever needs the person", "chromium", R, '(back?.kind === "waiting" && !recovery?.next_check_at) ||', ""),
    ("a known time does not count", "whoever needs the person", "chromium", R, '(back?.kind === "waiting" && !recovery?.next_check_at) ||', 'back?.kind === "waiting" ||'),
    ("a worker without a task asks the person", "a worker without a task that does not listen", "chromium", "ui/src/waiting/unread.ts", 'return task?.ended || task?.warning ? "person" : "team";', 'return !task || task.ended || task.warning ? "person" : "team";', "deaf-mark.spec.ts"),
    ("a stopped deaf worker stays grey", "stopped without handing its task in", "chromium", "ui/src/waiting/unread.ts", 'return task?.ended || task?.warning ? "person" : "team";', 'return "team";', "deaf-mark.spec.ts"),
    ("a letter of a gone giver is not counted", "whoever gave the task is gone", "chromium", R, "      Boolean(terminal.waits) ||\n", "", "deaf-mark.spec.ts"),
    ("every stop of a task stays in sight", "whoever needs the person", "chromium", R, "!(why?.goes_on && !why.try_failed && returnsAt)", "true"),
    ("a promise without a time folds", "whoever needs the person", "chromium", R, "!(why?.goes_on && !why.try_failed && returnsAt)", "!why?.goes_on"),
    ("the launch notice is folded away", "a no-report notice opens", "chromium", T, "before.has(row.roleId) || needsPerson(row)", "before.has(row.roleId)", "launch-notice.spec.ts"),
    ("the badge pushes the notice out", "whoever needs the person", "chromium", "ui/src/team/team.css", "    .agent-row-line:has(.roster-launch)\n    .role-control,\n", "    .agent-row-line:has(.none)\n    .role-control,\n"),
    ("the badge pushes the hooks out", "whoever needs the person", "chromium", "ui/src/team/team.css", ".agent-row-line:has(:is(.unread-mail-mark, .hook-status-chip))", ".agent-row-line:has(.unread-mail-mark)"),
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
