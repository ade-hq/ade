# The same, with the record as it was: a start that was asked first for any reason.
def edit(p, pairs):
    s = open(p).read()
    for a, b in pairs:
        assert s.count(a) == 1, (p, s.count(a), a)
        s = s.replace(a, b)
    open(p, "w").write(s)

C = "crates/ade-core/src/"
R = C + "pty/lifecycle/roles/recovery.rs"
s = open(R).read()
i = s.index("        let on_time = by_time\n")
j = s.index("        let told = match heard.told(", i)
s = s[:i] + "        let on_time = false;\n" + s[j:]
open(R, "w").write(s)
edit(R, [(
    "            let on_time = client == AccountClient::ClaudeCode\n                && (proven || spare.is_some() && by_time.is_some());\n",
    "            let on_time = false;\n")])
edit(R, [("                self.asked_by_time,\n", "                self.asked.is_some(),\n")])
