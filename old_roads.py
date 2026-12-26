# The three roads as they were before the commit, with nothing else changed.
def edit(p, pairs):
    s = open(p).read()
    for a, b in pairs:
        assert s.count(a) == 1, (p, s.count(a), a)
        s = s.replace(a, b)
    open(p, "w").write(s)

C = "crates/ade-core/src/"
edit(C + "accounts/claude_question.rs", [(
    "            return Ok(self.status_before_start(row, cwd, None));\n",
    "            return Ok(Live::SignIn(row.account.sign_in.clone()));\n")])
edit(C + "accounts/moves.rs", [(
    "        if row.account.client != AccountClient::Codex {\n            return self.plan_signed_in(row, cwd, Start::Again);\n",
    "        if row.account.client != AccountClient::Codex {\n            return Ok(());\n")])
edit(C + "pty/lifecycle/roles/recovery.rs", [(
    "            if client == AccountClient::ClaudeCode {\n                let on_time",
    "            if client == AccountClient::ClaudeCode\n                && (proven || spare.is_some() && by_time.is_some())\n            {\n                let on_time")])
