# Probe only: names every refusal of a paid account, by file and line, without moving a line.
import pathlib

def swap(path, old, new):
    p = pathlib.Path("crates/ade-core/src") / path
    t = p.read_text()
    assert t.count(old) == 1, (path, old, t.count(old))
    assert old.count("\n") == new.count("\n"), (path, old)
    p.write_text(t.replace(old, new))

swap("accounts/moves.rs",
     "fn non_metered(row: &AccountRecord) -> bool {\n",
     "#[track_caller] fn non_metered(row: &AccountRecord) -> bool { let at = std::panic::Location::caller(); let ok =\n")
swap("accounts/moves.rs",
     "        && row.account.client.definition().capabilities.plan_may_choose\n}\n",
     "        && row.account.client.definition().capabilities.plan_may_choose; if !ok { eprintln!(\"PROBE refused non_metered called at {}:{}\", at.file(), at.line()); } ok\n}\n")
swap("accounts/moves.rs",
     "pub(crate) fn metered_refusal(\n",
     "#[track_caller] pub(crate) fn metered_refusal(\n")
swap("accounts/moves.rs",
     "    (!non_metered(row)).then(|| metered(&row.account.id, false))\n}\n",
     "    let at = std::panic::Location::caller(); (!non_metered(row)).then(|| { eprintln!(\"PROBE refused metered_refusal called at {}:{}\", at.file(), at.line()); metered(&row.account.id, false) })\n}\n")
swap("pick/evaluate.rs",
     "    if account.is_metered() {\n",
     "    if account.is_metered() { eprintln!(\"PROBE refused pick/evaluate.rs:{} metered\", line!());\n")
