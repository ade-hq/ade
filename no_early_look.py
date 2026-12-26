# The start's own obstacles are not looked at before the question.
p = "crates/ade-core/src/pty/lifecycle/roles/recovery.rs"
s = open(p).read()
i = s.index("    fn in_the_way(")
a = "    ) -> Result<Option<Attempt>> {\n"
j = s.index(a, i) + len(a)
open(p, "w").write(s[:j] + "        if std::env::var_os(\"NEVER_SET\").is_none() {\n            return Ok(None);\n        }\n" + s[j:])
