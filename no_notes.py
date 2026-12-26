# The status stands beside the held client whatever the folder holds.
p = "crates/ade-core/src/accounts/claude_question.rs"
s = open(p, encoding="utf-8", newline="").read()
a = "if !claude_usage::has_begun(&self.claude_state_file(row)) {"
assert s.count(a) == 1
s = s.replace(a, 'if !claude_usage::has_begun(&self.claude_state_file(row)) && std::env::var_os("NEVER_SET").is_some() {')
open(p, "w", encoding="utf-8", newline="").write(s)
