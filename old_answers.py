# A start by an announced time does not use the answer that was given a moment ago, as before.
def edit(p, pairs):
    s = open(p).read()
    for a, b in pairs:
        assert s.count(a) == 1, (p, s.count(a), a)
        s = s.replace(a, b)
    open(p, "w").write(s)

C = "crates/ade-core/src/"
edit(C + "accounts/claude_question.rs", [(
    "told.filter(|live| start != Start::ByTime || !matches!(live, Live::NoAnswer))",
    "told.filter(|_| start != Start::ByTime)")])
