"""Takes one part of the change away at a time; its case must fail on its own assertion."""
import re, subprocess, sys
P, C, S = "ui/src/core/WorktreePanel.tsx", "ui/src/core/WorktreeCleanup.tsx", "ui/src/core/worktree-table.css"
H = "ui/src/shell/hold-place.ts"
W, T = "worktree-cleanup.spec.ts", "task-folders.spec.ts"
parts = [
    ("a link leads nowhere", "is found among 240", "webkit", C, "onClick={() => props.onFolder(row().worktree)}", "onClick={() => undefined}", W),
    ("a new reading draws the rows anew", "stays open as the person left it", "chromium", P, "keyed={(worktree) => worktree.id}", "keyed={(worktree) => `${worktree.id}${String(Math.random())}`}", W),
    ("a new reading draws the rows anew, WebKit", "stays open as the person left it", "webkit", P, "keyed={(worktree) => worktree.id}", "keyed={(worktree) => `${worktree.id}${String(Math.random())}`}", W),
    ("the touch area lies over the box", "stays open as the person left it", "chromium", S, "  z-index: -1;\n", "", W),
    ("a cut-off folder is in both lines", "is named on top once", "chromium", C, ".filter((row) => cleanup.refused(row) && !row.folder.partly_removed)", ".filter((row) => cleanup.refused(row))", W),
    ("the press on the removal says nothing", "says what to do first", "chromium", P, "    if (!found) return null;", "    if (found) return null;\n    if (!found) return null;", W),
    ("programs are not named", "asks about the person", "chromium", P, "folder?.reason === \"outside_program\"", "folder?.reason === \"busy\"", W),
    ("a pressed row is not held", "stays under the finger", "webkit", H, "  if (page) {\n", "  if (page && !list) {\n", W),
    ("the number is not read again", "is found among 240", "webkit", P, 'folder?.reason === "uncommitted" && !folder.partly_removed', 'folder?.reason === "busy"', W),
    ("a link has the height of one line", "draws no text over another at 390px", "webkit", S, "  min-block-size: 0;\n  padding-block: 0;", "  margin-block: calc((1lh - var(--touch-target)) / 2);", T),
]
bad = 0
for name, case, engine, path, old, new, spec in parts:
    text = open(path).read()
    changed = text
    if name.startswith("a new reading"):
        a = text.index("      <WorktreeList\n"); b = text.index("      <Show when={!props.project.sandbox}>", a)
        changed = text[:a] + "      <Show when={listed() + 1} keyed>{() => (\n" + text[a:b] + "      )}</Show>\n" + text[b:]
    elif text.count(old) != 1:
        print(f"## {name}: the text is not there once ({text.count(old)})"); bad = 1; continue
    else:
        changed = text.replace(old, new)
    open(path, "w").write(changed)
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
