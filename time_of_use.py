# A shared answer gets the time of its use, as before.
def edit(p, pairs):
    s = open(p).read()
    for a, b in pairs:
        assert s.count(a) == 1, (p, s.count(a), a)
        s = s.replace(a, b)
    open(p, "w").write(s)

C = "crates/ade-core/src/"
p = C + "pty/lifecycle/roles/recovery.rs"
edit(p, [("service.sign_in_told_at(account, cwd)", "now()"), ("service.sign_in_told_at(&account, cwd)", "now()")])
