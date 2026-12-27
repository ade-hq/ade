# How the stand-in of Claude Code writes the brief that the old case reads.
import sys
P = "crates/ade-core/tests/fixtures/claude/cli-writes.mjs"
WRITE = '      fs.writeFileSync(join(dir, name + ".brief"), option("--"));\n'
LOG = '      fs.appendFileSync("/tmp/prompts.log", JSON.stringify([name, option("--").length, option("--").includes("ade mail inbox")]) + "\\n");\n'
GAP = '''      const late = fs.openSync(join(dir, name + ".brief"), "w");
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 150);
      fs.writeSync(late, option("--"));
      fs.closeSync(late);
'''
WHOLE = '''      fs.writeFileSync(join(dir, name + ".brief.tmp"), option("--"));
      fs.renameSync(join(dir, name + ".brief.tmp"), join(dir, name + ".brief"));
'''
text = open(P).read()
assert text.count(WRITE) == 1
how = {"as_is": WRITE, "gap": GAP, "whole": WHOLE}[sys.argv[1]]
open(P, "w").write(text.replace(WRITE, LOG + how))
