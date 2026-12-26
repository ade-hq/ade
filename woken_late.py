# The scene as it was, with a look woken right before the reset comes.
p="crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/own_stops/announced_reset/signed_outside.rs"
s=open(p).read()
a="        one_more_look(&core).await;\n        client_says(&pair.first, \"api_key\");\n"
assert s.count(a)==1
s=s.replace(a,"        client_says(&pair.first, \"api_key\");\n")
b="        reset_comes(&core, reset);\n        assert!(gate.parks_within(BOUND), \"waiting for the judgement\");\n"
assert s.count(b)==1
s=s.replace(b,"        under_lock(&core, || looks_again(&core));\n"+b); open(p,"w").write(s)
