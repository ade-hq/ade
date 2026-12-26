# The client takes 1.2 s to name a key, so a wake half a second after the reset falls into the look.
p = "crates/ade-core/src/ipc/control/tests.rs"
s = open(p, encoding="utf-8", newline="").read()
a = '                    if method == "silent" {\n                        return;\n                    }\n'
assert s.count(a) == 1
b = '                    if method == "api_key" {\n                        let _ = ctx.sleep(std::time::Duration::from_millis(1200));\n                    }\n'
open(p, "w", encoding="utf-8", newline="").write(s.replace(a, a + b))
