"""The red control of ADE-967: the status runs without an introduced client, as on main."""
path = "crates/ade-core/src/accounts/claude_introduction.rs"
with open(path, encoding="utf-8", newline="") as file:
    text = file.read()
old = "let turn = if turn.beside() {"
assert text.count(old) == 1
with open(path, "w", encoding="utf-8", newline="") as file:
    file.write(text.replace(old, "let turn = if turn.beside() || std::hint::black_box(true) {"))
