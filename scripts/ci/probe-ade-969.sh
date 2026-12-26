#!/usr/bin/env bash
# Probe for ADE-969, on its own branch only: why a Codex agent stands without a reset to wait for.
set -uo pipefail
CASE=a_reset_sends_no_codex_agent_on_where_a_key_pays
FILE=crates/ade-core/src/ipc/control/tests/account_plan/standing/restart.rs
python3 - <<'P' || exit 1
p = "crates/ade-core/src/pty/standing.rs"
s = open(p).read()
a = '''            let _ = service.read_limits_beside_session(&role.account);
'''
assert s.count(a) == 1
s = s.replace(a, '''            let stored = || {
                let store = store.lock().expect("store poisoned");
                let row = store.account(&role.account).ok().flatten();
                row.and_then(|row| row.account.limits)
            };
            let line = |reading: &Option<AccountLimitReading>| {
                let reading = reading.as_ref();
                reading.map(|one| format!("{:?} of {}, {:?}", one.verdict, one.read_at, one.windows.iter().map(|w| w.resets_at.clone()).collect::<Vec<_>>()))
            };
            let judged = line(&reading);
            // The scene: this question is on its way while the case turns the clock back.
            if std::env::var_os("ADE_FORCE").is_some() && now() - role.since < 60 * 60_000 {
                let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
                while std::time::Instant::now() < until
                    && stored().is_some_and(|one| one.verdict != LimitVerdict::Full)
                {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            let begun = now();
            let before = line(&stored());
            let answer = service.read_limits_beside_session(&role.account).ok().and_then(|one| one.reading);
            eprintln!("ASKED {} for the stop of {}: judged by {judged:?}; stored when it asked {before:?}; answer {:?}", crate::supervisor::timestamp(begun), crate::supervisor::timestamp(role.since), line(&answer));
''')
open(p, "w").write(s)
P
build() {
  cargo test --locked -p ade-core --features sandbox --lib --no-run --message-format=json > build.json 2> build.log ||
    { grep -aA14 '^error' build.log | head -80; tail -5 build.log; echo "BUILD FAILED"; exit 1; }
  cp "$(python3 - <<'P'
import json
for line in open("build.json"):
    row = json.loads(line)
    if row.get("reason") == "compiler-artifact" and row.get("executable") and row["target"]["name"] == "ade_core":
        print(row["executable"])
P
)" "$PWD/$1"
}
build mended
python3 - "$FILE" <<'P' || exit 1
import sys
p = sys.argv[1]
s = open(p).read()
a = '''    // or no look would see a reset to wait for.
    two_looks(&core).await;
'''
assert s.count(a) == 1
open(p, "w").write(s.replace(a, "    // or no look would see a reset to wait for.\n"))
P
git --no-pager diff --stat
build before
mkdir -p logs
root=$PWD
one() { # <binary> <name>
  (cd "$root/crates/ade-core" && timeout 120 "$root/$1" "$CASE" --nocapture --test-threads=1) > "$root/logs/$2.log" 2>&1
  echo "$?" > "$root/logs/$2.exit"
}
rounds() { # <title> <binary> <rounds of 24>
  local round copy file red=0 all=0 ran=0
  for round in $(seq "$3"); do
    for copy in $(seq 24); do one "$2" "$1-$round-$copy" & done
    wait
  done
  for file in logs/"$1"-*.exit; do
    all=$((all + 1)); [[ $(cat "$file") == 0 ]] || red=$((red + 1))
    grep -aqE "^running 1 test" "${file%.exit}.log" && ran=$((ran + 1))
  done
  echo "COUNT $1: $red red of $all, $ran ran the case"
  grep -ahoE "panicked at [^ ]+" logs/"$1"-*.log | sort | uniq -c
  file=$(grep -LxE 0 logs/"$1"-*.exit | head -1); [[ -n $file ]] || file=logs/$1-1-1.exit
  echo "=== one of $1: ${file%.exit}, exit $(cat "$file")"
  grep -aE "ASKED|first look is over|before the failure|  reading:|awaited reset|the tab waits|limit_reset_proved|panicked|names no reason|test result" "${file%.exit}.log" | cut -c1-700 | head -40
}
# In each run: was a question on its way for the stop as it was before the case turned the clock back?
sorts() { # <title>
  python3 - "$1" <<'P'
import glob, re, sys
from datetime import datetime
when = lambda text: datetime.fromisoformat(text.replace("Z", "+00:00"))
count = {}
for path in sorted(glob.glob(f"logs/{sys.argv[1]}-*.exit")):
    red = open(path).read().strip() != "0"
    log = open(path[:-5] + ".log", errors="replace").read()
    asked = re.findall(r"^ASKED (\S+) for the stop of (\S+): judged by (.*?); stored when it asked (.*?); answer (.*)$", log, re.M)
    young = [row for row in asked if (when(row[0]) - when(row[1])).total_seconds() < 3600]
    late = [row for row in young if "Full" in row[3]]
    kind = "caught by the turned clock" if late else "over before it" if young else "none before it"
    key = (kind, "red" if red else "green")
    count[key] = count.get(key, 0) + 1
    if not red and "before" in sys.argv[1] and sys.argv[1].startswith("forced"):
        print("GREEN", path, kind)
        for row in asked: print("   ", row[0], "stop", row[1], "| stored", row[3][:60], "| answer", row[4][:60])
for key, n in sorted(count.items()): print("SORT", sys.argv[1], *key, n)
P
}
export ADE_FORCE=1
rounds forced-before before 4
sorts forced-before
rounds forced-mended mended 2
sorts forced-mended
