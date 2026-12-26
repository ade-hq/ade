"""The waiting row built in a tracked place again: 933's own case and 76's have to fall, on the focus."""
import re, subprocess, sys
p = "ui/src/core/CoreRoster.tsx"; s = open(p).read()
a = "fallback={untrack(() => waitingItem(createMemo(() => row().waiting!)))}"; assert s.count(a) == 1
open(p, "w").write(s.replace(a, "fallback={waitingItem(createMemo(() => row().waiting!))}"))
subprocess.run(["git", "diff", "-U0", "--", "ui/src"], check=True)
subprocess.run(["bun", "run", "build"], check=True, stdout=subprocess.DEVNULL)
run = subprocess.run(["bun", "run", "e2e:browser", "--reporter=list", "--project=webkit", "agents-tree.spec.ts", "global-roster.spec.ts", "--grep", "keeps"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
out = re.sub(r"\x1b\[[0-9;]*m", "", run.stdout); print(out[-9000:])
sys.exit(0 if re.search(r"^ +2 failed", out, re.M) and out.count("toBeFocused") >= 2 else 1)
