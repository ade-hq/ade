#!/usr/bin/env bash
# Diagnosis for ADE-969, on its own branch only: which refusal keeps the agent of the person's Codex folder down.
set -uo pipefail
python3 - <<'P' || exit 1
p = "crates/ade-core/src/pty/standing.rs"
s = open(p).read()
def once(a, b):
    global s
    assert s.count(a) == 1, (s.count(a), a)
    s = s.replace(a, b)
once('''        let checked = check_own_account_pays(service, &record, &session, cwd.as_path());
''', '''        let asked = std::time::Instant::now();
        let checked = check_own_account_pays(service, &record, &session, cwd.as_path());
        eprintln!("SEEN {} payer after {:?}: {:?}", crate::supervisor::timestamp(now()), asked.elapsed(), checked.as_ref().err());
''')
once('''            None => match self.press(service, store, role) {
                Ok(()) => {
''', '''            None => match self.press(service, store, role) {
                Ok(()) => {
                    eprintln!("SEEN {} restarted", crate::supervisor::timestamp(now()));
''')
once('''                Err(refusal) => {
                    service.trace("recovery.standing_restart_refused");
''', '''                Err(refusal) => {
                    eprintln!("SEEN {} refused: {refusal:?}", crate::supervisor::timestamp(now()));
                    service.trace("recovery.standing_restart_refused");
''')
once('''        if changed {
            self.wait_changed(&role.terminal, role.generation);
        }
        Ok(false)
    }

    /// What the settings''', '''        if changed {
            eprintln!("SEEN {} obstacle {obstacle:?}, again at {:?}", crate::supervisor::timestamp(now()), retry_at.map(crate::supervisor::timestamp));
            self.wait_changed(&role.terminal, role.generation);
        }
        Ok(false)
    }

    /// What the settings''')
open(p, "w").write(s)
P
git --no-pager diff --stat
cargo test --locked -p ade-core --features sandbox --lib --no-run --message-format=json > build.json 2> build.log
status=$?
if ((status)); then grep -aA14 '^error' build.log | head -80; tail -5 build.log; exit 1; fi
binary=$(python3 - <<'P'
import json
for line in open("build.json"):
    row = json.loads(line)
    if row.get("reason") == "compiler-artifact" and row.get("executable") and row["target"]["name"] == "ade_core":
        print(row["executable"])
P
)
echo "binary $binary, $(nproc) processors"
case=a_reset_sends_an_agent_in_the_persons_codex_folder_on_but_not_where_a_key_pays
mkdir -p logs
root=$PWD
one() { (cd "$root/crates/ade-core" && timeout 300 "$binary" "$case" --nocapture --test-threads=1) > "$root/logs/$1.log" 2>&1; echo "$?" > "$root/logs/$1.exit"; }
alone=0 loaded=0
for round in $(seq 5); do one "alone-$round"; [[ $(cat "logs/alone-$round.exit") == 0 ]] || alone=$((alone + 1)); done
echo "alone: $alone of 5 red"
for round in $(seq 12); do
  for copy in $(seq 24); do one "load-$round-$copy" & done
  wait
done
for file in logs/load-*.exit; do [[ $(cat "$file") == 0 ]] || loaded=$((loaded + 1)); done
echo "24 at once, 12 rounds: $loaded of 288 red"
echo "=== a green one"
grep -aE "SEEN|test result" logs/alone-1.log | cut -c1-900
shown=0
for file in logs/*.exit; do
  [[ $(cat "$file") == 0 ]] && continue
  shown=$((shown + 1)); ((shown > 6)) && break
  echo "=== ${file%.exit}, exit $(cat "$file")"
  cut -c1-1500 "${file%.exit}.log" | tail -90
done
echo "=== every refusal and obstacle, by number"
grep -ahoE "SEEN [^ ]+ (refused|obstacle|payer).*" logs/*.log | sed -E 's/SEEN [^ ]+ //; s/after [^:]+:/:/; s/again at .*//; s/[0-9a-f]{8}-[0-9a-f-]{27}/ID/g' | cut -c1-500 | sort | uniq -c | sort -rn | head -20
((alone + loaded == 0))
