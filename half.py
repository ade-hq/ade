"""The keeper without its scroll listener: both cases have to fall at their last assertion, on the card in view."""
import re, subprocess, sys
engine = sys.argv[1]
p = "ui/src/team/roster-target.ts"; s = open(p).read()
a = '  addEventListener("scroll", onScroll, { capture: true, passive: true });\n'; assert s.count(a) == 1
open(p, "w").write(s.replace(a, ""))
subprocess.run(["git", "diff", "-U0", "--", "ui/src"], check=True)
subprocess.run(["bun", "run", "build"], check=True, stdout=subprocess.DEVNULL)
run = subprocess.run(["bun", "run", "e2e:browser", "--reporter=list", f"--project={engine}", "--workers=1", "global-roster.spec.ts", "agents-tree.spec.ts", "--grep", "when the pane clamps"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
out = re.sub(r"\x1b\[[0-9;]*m", "", run.stdout); print(out[-9000:])
sys.exit(0 if re.search(r"^ +2 failed", out, re.M) and "Error: the scroll clamp leaves the card in view" in out and "Error: the scroll clamp leaves the card of the branch in view" in out else 1)
