"""Runner-only observations around the existing real-client fixture's keys."""
from pathlib import Path
from sys import argv

path = Path("crates/ade-core/tests/codex_real.rs")
source = path.read_text()
old_guard = '                if core.screen(&id).contains(TRUST) {\n                    core.types(&id, "\\r");\n                }\n'
guard = '                let screen = core.screen(&id);\n                if screen.lines().any(|line| {\n                    line.trim_start()\n                        .strip_prefix(\'›\')\n                        .is_some_and(|selected| selected.contains(TRUST))\n                }) {\n                    core.types(&id, "\\r");\n                }\n'
if old_guard in source:
    assert source.count(old_guard) == 1
    source = source.replace(old_guard, guard)
assert source.count(guard) == 1
with_key_trace = '''            let screen = core.screen(&id);
            if screen.contains(TRUST) {
                if std::env::var_os("ADE_CODEX_DROP_TWO").is_some() {
                    eprintln!("before key 2 (withheld):\n{screen}");
                } else {
                    eprintln!("before key 2:\n{screen}");
                    core.types(&id, "2");
                }
                thread::sleep(Duration::from_secs(1));
''' + guard.replace('                    core.types',
                    '                    eprintln!("before Enter:\\n{screen}");\n                    core.types')
old = '''            if core.screen(&id).contains(TRUST) {
                core.types(&id, "2");
                thread::sleep(Duration::from_secs(1));
''' + guard
assert source.count(old) == 1
source = source.replace(old, with_key_trace)
old = '        self.core.write("agent.stop", stopped);'
new = '''        let clock = std::time::Instant::now();
        self.core.write("agent.stop", stopped);
        let stop_ms = clock.elapsed().as_millis();'''
assert source.count(old) == 1
source = source.replace(old, new)
old = '''        let started = self.core.write("agent.relaunch", args);
        self.turn(started, turns)'''
new = '''        let started = self.core.write("agent.relaunch", args);
        let receipt_ms = clock.elapsed().as_millis();
        let turn = self.turn(started, turns);
        let ready_ms = clock.elapsed().as_millis();
        println!("paired timing {session} stop_ms={stop_ms} receipt_ms={receipt_ms} ready_ms={ready_ms}");
        turn'''
assert source.count(old) == 1
source = source.replace(old, new)
path.write_text(source + "\n" + Path(argv[1]).read_text(), newline="\n")
