# The last steps of a core that does not stop by itself.
p = "crates/ade-core/src/ipc/control/tests.rs"
s = open(p, encoding="utf-8", newline="").read()
a = 'assert!(thread::panicking(), "the core did not stop by itself");'
assert s.count(a) == 1
s = s.replace(a, '''let last: Vec<String> = {
                    let trace = self.trace.0.lock().unwrap();
                    let steps = trace.iter().rev().filter_map(|event| match event.stage {
                        Stage::Core(step) => Some(format!("{step} at {} ms", event.at.as_millis())),
                        _ => None,
                    });
                    steps.take(40).collect()
                };
                eprintln!("ran: STOP forced, the last steps, newest first: {}", last.join(", "));
                ''' + a)
open(p, "w", encoding="utf-8", newline="").write(s)
