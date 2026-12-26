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
change(Q, [
    ("        while matches!(ctx.next_event(true, INTRODUCED), Ok(Event::Resize(_))) {}\n",
     "        let came = Utc::now().timestamp_millis();\n        let end = loop {\n            match ctx.next_event(true, INTRODUCED) {\n                Ok(Event::Resize(_)) => {}\n                other => break format!(\"{other:?}\"),\n            }\n        };\n        println!(\"ran: introduced {} from {came} to {}: {end}\", ctx.pid(), Utc::now().timestamp_millis());\n"),
    ("const INTRODUCED: Duration = Duration::from_secs(2);", "const INTRODUCED: Duration = Duration::from_millis(8000);"),
])
change(S, [
    ("                    Run::Ended(..) => return None,\n",
     "                    Run::Ended(..) => {\n                        println!(\"ran: the answer of a status is thrown away at {}, asked at {at}\", now());\n                        return None;\n                    }\n"),
])
