# The word of any start counts, as before the binding.
p = "crates/ade-core/src/accounts/claude_question.rs"
s = open(p, encoding="utf-8", newline="").read()
a = "let fresh = told.word.at > due && (0..=WORD_MS)"
assert s.count(a) == 1
s = s.replace(a, "let _ = due;\n        let fresh = (0..=WORD_MS)")
open(p, "w", encoding="utf-8", newline="").write(s)
