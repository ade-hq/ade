# The starts as they were before the second commit: only an account of which nobody ever said who pays is asked.
p = "crates/ade-core/src/accounts/claude_question.rs"
s = open(p).read()
a = "        let Some(row) = self.by_a_stored_plan(id)? else {\n            return Ok(());\n        };\n"
assert s.count(a) == 1
s = s.replace(a, "        let Some(row) = self.by_a_stored_plan(id)?.filter(|_| false) else {\n            return Ok(());\n        };\n")
open(p, "w").write(s)
