"""The red control of ADE-967: a client is started whatever the settings name."""
path = "crates/ade-core/src/accounts/claude_introduction.rs"
with open(path, encoding="utf-8", newline="") as file:
    text = file.read()
old = "match claude_key::settings(row.canonical.as_path(), cwd, &env) {"
assert text.count(old) == 1
with open(path, "w", encoding="utf-8", newline="") as file:
    file.write(text.replace(old, "match Some(claude_key::settings(row.canonical.as_path(), cwd, &env)).filter(|_| false).unwrap_or(Settings::NoKey) {"))
