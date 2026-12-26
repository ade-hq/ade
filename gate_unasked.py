# A new session after a stop at a bound begins with nobody asked, as before.
def edit(p, pairs):
    s = open(p).read()
    for a, b in pairs:
        assert s.count(a) == 1, (p, s.count(a), a)
        s = s.replace(a, b)
    open(p, "w").write(s)

C = "crates/ade-core/src/"
edit(C + "pty/lifecycle/handovers.rs", [(
    "if args.source.stands() || matches!(args.source, ManagedSource::Gate) {", "if args.source.stands() {")])
