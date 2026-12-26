import sys
def change(path, pairs):
    text = open(path, encoding="utf-8", newline="").read()
    for old, new in pairs:
        assert text.count(old) == 1, (path, text.count(old), old)
        text = text.replace(old, new)
    open(path, "w", encoding="utf-8", newline="").write(text)
Q = "crates/ade-core/tests/fixtures/claude/question.rs"
W = "crates/ade-core/src/accounts/whole_run.rs"
S = "crates/ade-core/src/accounts/sign_in.rs"
change(W, [("const HOLD: Duration = Duration::from_secs(31);", "const HOLD: Duration = Duration::from_secs(3);")])
