"""Runner-only observations around the existing real-client fixture's keys."""
from pathlib import Path
from sys import argv

path = Path("crates/ade-core/tests/codex_real.rs")
source = path.read_text()
old = '''            if core.screen(&id).contains(TRUST) {
                core.types(&id, "2");
                thread::sleep(Duration::from_secs(1));
                if core.screen(&id).contains(TRUST) {
                    core.types(&id, "\\r");
                }
            }'''
new = '''            let screen = core.screen(&id);
            if screen.contains(TRUST) {
                if std::env::var_os("ADE_CODEX_DROP_TWO").is_some() {
                    eprintln!("before key 2 (withheld):\\n{screen}");
                } else {
                    eprintln!("before key 2:\\n{screen}");
                    core.types(&id, "2");
                }
                thread::sleep(Duration::from_secs(1));
                let screen = core.screen(&id);
                if screen.contains(TRUST) {
                    eprintln!("before Enter:\\n{screen}");
                    core.types(&id, "\\r");
                }
            }'''
assert source.count(old) == 1
source = source.replace(old, new)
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
