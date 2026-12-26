# The three roads as they were before the commit, with nothing else changed.
def edit(p, pairs):
    s = open(p).read()
    for a, b in pairs:
        assert s.count(a) == 1, (p, s.count(a), a)
        s = s.replace(a, b)
    open(p, "w").write(s)

C = "crates/ade-core/src/"
edit(C + "accounts/claude_question.rs", [(
    "            || start != Start::ByHand && claude_usage::unaskable(row).is_some()\n        {\n",
    "        {\n"), (
    "        // One answer serves every role that goes on: its",
    "        if start != Start::ByHand && claude_usage::unaskable(row).is_some() {\n"
    "            return Ok(Live::SignIn(row.account.sign_in.clone()));\n        }\n"
    "        // One answer serves every role that goes on: its")])
edit(C + "accounts/moves.rs", [(
    "        if row.account.client != AccountClient::Codex {\n            return self.plan_signed_in(row, cwd, Start::Again);\n",
    "        if row.account.client != AccountClient::Codex {\n            return Ok(());\n")])
edit(C + "pty/lifecycle/roles/recovery.rs", [(
    "            if client == AccountClient::ClaudeCode {\n                let key",
    "            if on_time {\n                let key")])
edit(C + "pty/lifecycle/handovers.rs", [(
    "if args.source.stands() || matches!(args.source, ManagedSource::Gate) {", "if args.source.stands() {")])
