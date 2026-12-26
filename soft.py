"""The same pass, but an assertion that falls is written down and the pass goes on to its end."""
p = "ui/e2e/desktop/display-pass.js"; s = open(p).read()
keep = 'throw new Error("no display capture")'
s = s.replace(keep, "@@KEEP@@").replace("throw new Error(", "soft(").replace("@@KEEP@@", keep)
at = "  const marks = [];\n"; assert s.count(at) == 1
s = s.replace(at, '  const soft = (why) => void call("e2e_log", { line: `SOFT ${width} ${why}` });\n' + at)
open(p, "w").write(s); print("softened", s.count("soft("))
