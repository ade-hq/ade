# An answer wakes nobody, as before.
def edit(p, pairs):
    s = open(p).read()
    for a, b in pairs:
        assert s.count(a) == 1, (p, s.count(a), a)
        s = s.replace(a, b)
    open(p, "w").write(s)

C = "crates/ade-core/src/"
edit(C + "accounts/claude_question.rs", [(
    "if matches!(live, Live::SignIn(_)) {", "if false && matches!(live, Live::SignIn(_)) {")])
