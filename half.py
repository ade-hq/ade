"""Without the mark the question's own case has to fall, on the name of the folder."""
import re, subprocess, sys
p = "ui/src/core/WorktreeCleanup.tsx"; s = open(p).read()
a = "<Show when={props.cleanup.mark(props.worktree)}>"; assert s.count(a) == 1
open(p, "w").write(s.replace(a, '<Show when={props.cleanup.mark(props.worktree) && ""}>'))
subprocess.run(["git", "diff", "-U0", "--", "ui/src"], check=True)
subprocess.run(["bun", "run", "build"], check=True, stdout=subprocess.DEVNULL)
run = subprocess.run(["bun", "run", "e2e:browser", "--reporter=list", "--project=chromium", "worktree-cleanup.spec.ts", "--grep", "by the time it was made"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
out = re.sub(r"\x1b\[[0-9;]*m", "", run.stdout); print(out[-5000:])
sys.exit(0 if re.search(r"^ +1 failed", out, re.M) and "toHaveText" in out else 1)
