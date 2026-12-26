"""Takes one part of the change away at a time; its case must fail on its own assertion."""
import re, subprocess, sys
R, T = "ui/src/core/CoreRoster.tsx", "ui/src/core/roster-tree.ts"
parts = [
    ("a worker with a task is the person's to see to", "a worker with a task that", "chromium", "ui/src/waiting/unread.ts",
     'return task ? "team" : "person";', 'return "person";', "deaf-mark.spec.ts"),
    ("a letter that is the person's leaves the mark grey", "a worker with a task that", "chromium", "ui/src/waiting/unread.ts",
     'if (waits?.reason === "unread") return "person";', "", "deaf-mark.spec.ts"),
    ("the fold does not count the person's letter", "a worker with a task that", "chromium", R,
     "Boolean(terminal.waits) ||", "", "deaf-mark.spec.ts"),
    ("a worker without a task asks nothing", "a worker without a task that", "chromium", "ui/src/waiting/unread.ts",
     'return task ? "team" : "person";', 'return "team";', "deaf-mark.spec.ts"),
    ("a lead with a task asks nothing", "a lead that does not listen", "chromium", "ui/src/waiting/unread.ts",
     'if (!isWorkSeat(set)) return "person";', "", "deaf-mark.spec.ts"),
    ("the second line begins under the button", "the state under a mark", "webkit", "ui/src/core/core.css",
     "  padding-inline-start: var(--summary-start);\n", "", "deaf-mark.spec.ts"),
    ("the second line lies on the edge", "the state under a mark", "webkit", "ui/src/core/core.css",
     "margin-block: 0.375rem;", "margin-block: 0.375rem 0;", "deaf-mark.spec.ts"),
    ("every row asks again", "asks for no other agent", "chromium", R,
     "createMemo(() => row().terminal!)", "() => row().terminal!"),
    ("the title brings another agent's change", "asks for no other agent", "chromium", R,
     "createMemo(() => row().gone)", "() => row().gone"),
    ("nobody is called by its review", "who holds a review", "chromium", "ui/src/core/RoleControl.tsx",
     'return reviews && !keeps ? "reviewer" : control.set;', "return control.set;"),
    ("only a worker is called by its review", "who holds a review", "chromium", "ui/src/core/RoleControl.tsx",
     "return reviews && !keeps ?", 'return reviews && control.set === "worker" ?'),
    ("a PM with a review loses its label", "who holds a review", "chromium", "ui/src/core/RoleControl.tsx",
     'control.set === "pm" || ', ""),
    ("a lead with a review loses its label", "who holds a review", "chromium", "ui/src/core/RoleControl.tsx",
     ' || control.set === "lead"', ""),
    ("a mark is cut beside a long name", "a mark in a nested row", "webkit", "ui/src/team/team.css",
     "min-inline-size: min(17rem, 100%);", "min-inline-size: 0;", "deaf-mark.spec.ts"),
    ("the letter and the other mark stand together", "a mark in a nested row", "webkit", "ui/src/team/team.css",
     ".agent-row-title:has(> .unread-mail-mark)\n  > .deaf-mark {", ".agent-row-title:has(> .unread-none)\n  > .deaf-mark {", "deaf-mark.spec.ts"),
    ("the tab names the rights and not the review", "who holds a review", "chromium", "ui/src/core/RoleTabHeader.tsx",
     "reviews={props.task?.reviews}", ""),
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
