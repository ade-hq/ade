# The probe's own change: the steps between a client's answer and the start, each with its time.
# With the word "clock" the disk is measured beside them as in the run before.
import re
import sys


def change(path, pairs):
    text = open(path, encoding="utf-8", newline="").read()
    for old, new in pairs:
        assert text.count(old) == 1, (path, text.count(old), old)
        text = text.replace(old, new)
    open(path, "w", encoding="utf-8", newline="").write(text)


def timed(path, name, what, service="self"):
    text = open(path, encoding="utf-8", newline="").read()
    at = [m.start() for m in re.finditer(r"fn " + name + r"\(", text)]
    assert len(at) == 1, (path, name, len(at))
    end = text.index("{\n", at[0]) + 2
    line = f'        let _probe = crate::supervisor::ProbeStep::of({service}, "{what}");\n'
    open(path, "w", encoding="utf-8", newline="").write(text[:end] + line + text[end:])


A = "crates/ade-core/src/accounts/"
P = "crates/ade-core/src/pty/lifecycle/"
C = "crates/ade-core/src/ipc/control/tests/account_plan/"
with_change = "fn introduce_claude(" in open(A + "claude_introduction.rs", encoding="utf-8").read() if __import__("os").path.exists(A + "claude_introduction.rs") else False
change("crates/ade-core/src/supervisor/mod.rs", [("pub(crate) fn now() -> i64 {\n", '''/// Says how long a step took when it ends.
pub(crate) struct ProbeStep(usize, &'static str, Instant);

impl ProbeStep {
    pub(crate) fn of(service: &Service, what: &'static str) -> Self {
        Self(std::ptr::from_ref(service) as usize, what, Instant::now())
    }
}

impl Drop for ProbeStep {
    fn drop(&mut self) {
        println!("step: {:#x} {} took {} ms up to {}", self.0, self.1, self.2.elapsed().as_millis(), now());
    }
}

pub(crate) fn now() -> i64 {
''')])
if with_change:
    timed(A + "claude_introduction.rs", "introduce_claude", "introduced client")
    timed(A + "claude_introduction.rs", "claude_status", "who pays, all of it")
    timed(A + "sign_in.rs", "claude_status_now", "status")
else:
    timed(A + "sign_in.rs", "claude_status", "status")
timed(P + "roles.rs", "launch_role", "launch", "service")
change(P + "managed_plan.rs", [("            silence::Due::Asks(accounts) => {\n", '''            silence::Due::Asks(accounts) => {
                println!("step: {:p} the look is due at {}", std::ptr::from_ref::<Service>(service), now());
''')])
change("crates/ade-core/src/store/entities.rs", [])
text = open("crates/ade-core/src/store/entities.rs", encoding="utf-8", newline="").read()
at = text.index("    pub fn apply(&mut self, changes: &[Change<'_>]) -> Result<(), StoreError> {\n")
end = text.index("{\n", at) + 2
commit = "        transaction.commit()?;\n"
where = text.index(commit, end)
text = (text[:where] + "        let probe_from = std::time::Instant::now();\n" + commit
        + '        if probe_from.elapsed().as_millis() >= 20 {\n'
        + '            println!("step: a write to the disk took {} ms up to {}", probe_from.elapsed().as_millis(), crate::supervisor::now());\n        }\n'
        + text[where + len(commit):])
open("crates/ade-core/src/store/entities.rs", "w", encoding="utf-8", newline="").write(text)

LATE = '''let from = now();
        let got = %s.launches.recv_timeout(Duration::from_secs(60));
        println!(
            "probe: %s, core {:p}, waited from {from} for {} ms, started {} ms after the look was due{}",
            Arc::as_ptr(&%s.service()), now() - from, now() - due,
            if now() - from > 10_000 { ", TOO LATE" } else { "" },
        );
        let %s = got.expect("the selected Claude generation started");
'''
change(C + "standing/stopped_work/orderly_stop/silent_sign_in.rs", [('''        let launch = last_launch(&team.core);
        assert_resume(&launch, &team.pair.second, &role.launch);
        let next = json!({"id": role.terminal["id"], "generation": 2});
        let _proof = verified_claude(&team.core, &next, &launch, true).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
''', '''        let due = work.rows(&team.core).remove(0)["until"].clone();
        let due = crate::wire::accounts::parse_limit_timestamp(due.as_str().unwrap_or_default());
        let due = due.unwrap_or_default();
        ''' + LATE % ("team.core", "ANSWER restarts {restarts}", "team.core", "launch") + '''        assert_resume(&launch, &team.pair.second, &role.launch);
        let next = json!({"id": role.terminal["id"], "generation": 2});
        let _proof = verified_claude(&team.core, &next, &launch, true).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
''')])
change(C + "old_numbers.rs", [('''        let successor = last_launch(&core);
        assert_resume(&successor, &pair.second, &source);
        let terminal = json!({"id": started["terminal"]["id"], "generation": 2});
''', '''        let due = now();
        ''' + LATE % ("core", "RECOVERY {state}", "core", "successor") + '''        assert_resume(&successor, &pair.second, &source);
        let terminal = json!({"id": started["terminal"]["id"], "generation": 2});
''')])
if sys.argv[1:] == ["clock"]:
    change("crates/ade-core/src/ipc/control/tests.rs", [("impl Drop for Core {\n    fn drop(&mut self) {\n", '''fn probe_clock() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        thread::spawn(|| {
            let path = std::env::temp_dir().join(format!("probe-disk-{}", std::process::id()));
            loop {
                let from = std::time::Instant::now();
                let mut file = std::fs::File::create(&path).unwrap();
                std::io::Write::write_all(&mut file, &[7; 4096]).unwrap();
                file.sync_all().unwrap();
                drop(file);
                let took = from.elapsed().as_millis();
                if took > 300 {
                    println!("step: DISK took {took} ms up to {}", now());
                }
                thread::sleep(Duration::from_millis(100));
            }
        });
    });
}

impl Drop for Core {
    fn drop(&mut self) {
        probe_clock();
''')])
