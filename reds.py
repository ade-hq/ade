"""One build with both steps switchable; each half is run on its own."""
import os, re, subprocess, sys
P = "crates/ade-core/src/tasks/mail.rs"
SPEC = "crates/ade-core/src/ipc/control/tests/stop_reasons/unread.rs"
s = open(P).read()
for old, new in (
    ("        && reachable(&to)?\n",
     '        && (std::env::var("HALF").as_deref() == Ok("giver") || reachable(&to)?)\n'),
    ("            .map_err(|_| internal())?\n        else {\n            return Ok(UnreadRecipient::Owner);\n",
     '            .map_err(|_| internal())?\n        else {\n            if std::env::var("HALF").as_deref() == Ok("nobody") {\n'
     "                return Ok(UnreadRecipient::RoleMail {\n                    to: TaskHolder::Role { role_id: role_id.clone() },\n"
     "                    work,\n                });\n            }\n            return Ok(UnreadRecipient::Owner);\n"),
):
    assert s.count(old) == 1, (s.count(old), old)
    s = s.replace(old, new)
open(P, "w").write(s)
print(subprocess.run(["git", "diff", "-U0", "--", P], capture_output=True, text=True).stdout)
lines = open(SPEC).read().split("\n")
fn = next(n for n, l in enumerate(lines) if "async fn passes_an_untold_role" in l)
want = next(n for n, l in enumerate(lines) if n > fn and '["waits"]["reason"], "unread"' in l) + 1
bad = 0
for half, title in (("", "both steps in place"), ("giver", "a giver that is gone still counts as reachable"),
                    ("nobody", "without a PM the letter goes to a role all the same")):
    run = subprocess.run(["cargo", "test", "--locked", "-p", "ade-core", "--lib", "role_to_the_person_without_a_pm"],
                         capture_output=True, text=True, env={**os.environ, "HALF": half})
    out = run.stdout + run.stderr
    open(f"artifacts/half-{half or 'none'}.log", "w").write(out)
    built = "test result:" in out
    for case in ("stopped", "removed"):
        res = re.search(rf"^test \S*passes_a_{case}_role\S* \.\.\. (\w+)", out, re.M)
        at = re.search(rf"passes_a_{case}_role\S*' .*?panicked at \S*unread\.rs:(\d+)", out)
        got = res.group(1) if res else "not run"
        ok = built and (got == "ok" if not half else got == "FAILED" and at and int(at.group(1)) == want)
        bad += not ok
        print(f"## {title}, {case}: {got} at line {at.group(1) if at else '-'} (wanted {'ok' if not half else want}) {'AS WANTED' if ok else 'NOT AS WANTED'}")
    if not built:
        print(out[-3000:])
sys.exit(bool(bad))
