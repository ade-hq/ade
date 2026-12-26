# Probe only: takes back the mend of the time proof, to see the new case red without it.
import pathlib

def swap(path, old, new):
    p = pathlib.Path(path)
    t = p.read_text()
    assert t.count(old) == 1, (path, old)
    p.write_text(t.replace(old, new))

a = "crates/ade-core/src/agents/standing.rs"
t = pathlib.Path(a).read_text()
start = t.index("            // A time that has passed is no proof:")
end = t.index("            return false;\n", start)
pathlib.Path(a).write_text(t[:start] + t[end:])
swap("crates/ade-core/src/pty/standing.rs", "let before = one.proved_by_reading();", "let before = one.proved();")
swap("crates/ade-core/src/pty/standing.rs", "let proved = !before && one.proved_by_reading();", "let proved = !before && one.proved();")
