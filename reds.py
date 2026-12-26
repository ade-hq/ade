"""Takes one part of the change away at a time; its case must fail on its own assertion."""
import re, subprocess, sys
R, T = "ui/src/core/CoreRoster.tsx", "ui/src/core/roster-tree.ts"
parts = [
    ("branches open by themselves", "only the person unfolds", "webkit", R,
     "if (opened().includes(roleId)) return true;", "return true;"),
    ("a new tab is drawn before its role is known", "changes only the numbers", "webkit", R,
     "props.roster.rolesLive(),", "false,"),
    ("no line under a lead without agents", "the first agent of a lead", "webkit", R,
     "startsAgents(item()) ||", ""),
    ("a removed agent's row goes at once", "an open branch grows", "webkit", R,
     "openBranches(tree(), isOpen, props.open ? last : undefined)", "openBranches(tree(), isOpen, undefined)"),
    ("an unconfirmed launch is not counted", "launch is not confirmed", "chromium", R,
     "launchUnconfirmed(terminal, own) ||", ""),
    ("a failed start is not counted", "says that a start failed", "chromium", R,
     'terminal.exit?.reason === "spawn_failed" ||', ""),
    ("the shell is held, not what scrolls the project", "what a person reads below", "webkit", "ui/src/shell/hold-place.ts",
     "const scroller = projectScroller();\n    if (!scroller || !isRendered(list)) return;", 'const scroller = document.getElementById("main");\n    if (!scroller || !isRendered(list)) return;'),
    ("a main row's state stands elsewhere", "the state stands in one place", "webkit", "ui/src/team/team.css",
     "    grid-area: state;\n    max-inline-size: 14rem;", "    grid-area: folder;"),
    ("every row names its folder", "a row names the folder only", "chromium", R,
     "Boolean(terminal.worktree_id);", "Boolean(terminal);"),
    ("a main row is as high as before", "at the smallest window", "webkit", "ui/src/team/team.css",
     '      "mark name name name state open"\n      "mark model account folder folder open";', '      "mark name name name name open"\n      "mark state state state state open"\n      "mark model account folder folder open";'),
    ("nobody is called by its review", "who holds a review", "chromium", "ui/src/core/RoleControl.tsx",
     'return reviews && !keeps ? "reviewer" : control.set;', "return control.set;"),
    ("only a worker is called by its review", "who holds a review", "chromium", "ui/src/core/RoleControl.tsx",
     "return reviews && !keeps ?", 'return reviews && control.set === "worker" ?'),
    ("a PM with a review loses its label", "who holds a review", "chromium", "ui/src/core/RoleControl.tsx",
     'control.set === "pm" || ', ""),
    ("a lead with a review loses its label", "who holds a review", "chromium", "ui/src/core/RoleControl.tsx",
     ' || control.set === "lead"', ""),
    ("the word stays beside the reason on a phone", "says why its agent stopped", "webkit", "ui/src/team/team.css",
     "    .agent-state[data-ended]\n", "    .agent-state[data-none]\n"),
    ("a long name lies over the badge", "leaves the folder out", "webkit", "ui/src/team/team.css",
     '    "mark name name open"\n    "mark state note open"', '    "mark name name open"\n    "mark name note open"'),
    ("a main row ends between two pixels", "from the palette as its rows grow", "chromium", "ui/src/team/team.css",
     ".agent-row-identity .agent-row-name {\n    line-height: 1.5rem;", ".agent-row-identity .agent-row-name {", "start-account.spec.ts"),
    ("every row is new with every change", "previews only each visible Start", "chromium", "ui/src/core/CoreRoster.tsx",
     "createMemo(() => row().terminal!)", "() => row().terminal!", "roster-start.spec.ts"),
    ("the jump does not wait for the press", "says that a start failed", "chromium", R,
     "rows().branches.has(target.head)", "tree().under.has(target.head)"),
    ("a phone keeps the folder", "leaves the folder out", "webkit", "ui/src/team/team.css",
     "  .roster-table[data-live] .roster-branch .agent-row-more > .agent-row-task {\n    display: none;\n  }", ""),
    ("the arrow stands beside two lines of three", "leaves the folder out", "webkit", "ui/src/team/team.css",
     '"mark more more open";\n  grid-template-rows: 1.5rem 1.5rem', '"mark more more more";\n  grid-template-rows: 1.5rem 1.5rem'),
    ("the folder follows the account in the table", "leaves the folder out", "webkit", "ui/src/team/team.css",
     "    grid-area: folder;\n  }\n\n  .roster-table[data-live]\n    .roster-branch\n    :is(", "    grid-area: more;\n  }\n\n  .roster-table[data-live]\n    .roster-branch\n    :is("),
    ("the title stands before the reason", "says why its agent stopped", "webkit", "ui/src/team/team.css",
     "  > :not(.roster-task-key, .roster-task-ended) {\n  display: none;", "  > :not(.roster-task-key, .roster-task-ended) {"),
    ("the mark does not open the branch", "who needs attention", "webkit", R,
     "if (!isOpen(roleId)) toggle(roleId);", ""),
    ("nothing holds the place", "what a person reads below", "webkit", R,
     'element ? holdPlace(element, ".roster-item, .row-fold") : undefined', "undefined"),
    ("a link does not open the branch", "a link to an agent", "chromium", R,
     "sought &&", "false && sought &&"),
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
