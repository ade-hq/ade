p = "crates/ade-core/src/accounts/claude_question.rs"
s = open(p).read()
import re
n = len(re.findall(r"const WORD_MS: i64 = 5_000;", s)); assert n == 1
open(p, "w").write(s.replace("const WORD_MS: i64 = 5_000;", "const WORD_MS: i64 = 65_000;"))
