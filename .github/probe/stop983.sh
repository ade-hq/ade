#!/usr/bin/env bash
set -euo pipefail

base=3bd91ed75a2824b7a77546f67aa5887feab68560
cases=ipc::control::tests::open_wait::unread::delivery
dispatch=crates/ade-core/src/ipc/dispatch.rs
stop=crates/ade-core/src/pty/open_wait.rs
mail=crates/ade-core/src/tasks/mail.rs
cargo_test=(cargo test --locked -p ade-core --features sandbox --lib)

red_case() {
    local name=$1 assertion=$2 status=0 log
    log=$(mktemp)
    "${cargo_test[@]}" -- "$cases::$name" --exact --nocapture > "$log" 2>&1 || status=$?
    cat "$log"
    if [[ $status -ne 101 ]] || ! grep -Fq 'test result: FAILED. 0 passed; 1 failed' "$log" ||
        ! grep -Fq "test $cases::$name ... FAILED" "$log" || ! grep -Fq "$assertion" "$log"; then
        printf 'Expected failure missing in %s at %s\n' "$name" "$assertion" >&2
        return 1
    fi
}

git merge-base --is-ancestor "$base" HEAD
trap 'git restore --source=HEAD --worktree -- "$dispatch" "$stop" "$mail"' EXIT
git restore --source="$base" --worktree -- "$dispatch" "$stop" "$mail"
node --input-type=module - "$mail" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const path = process.argv[2];
let contents = readFileSync(path, "utf8");
function before(needle, addition) {
    if (contents.split(needle).length !== 2) throw new Error(`Expected one ${needle}`);
    contents = contents.replace(needle, addition + needle);
}
before("/// What the core keeps about mail", "#[cfg(test)]\npub(crate) mod delivery_test;\n\n");
before("    pub(crate) lease_ms: Millis,", `    #[cfg(test)]
    pub(crate) delivery_test: Mutex<Option<Arc<delivery_test::Gate>>>,
`);
before("            lease_ms: 600_000,", `            #[cfg(test)]
            delivery_test: Default::default(),
`);
const commit = `        if self.ids.is_empty() && self.receipts.is_empty() {
            return;
        }
`;
const seam = `        #[cfg(test)]
        {
            let gate = service.mail.delivery_test.lock().unwrap().clone();
            if let Some(gate) = gate
                && matches!(&self.reader.holder, TaskHolder::Role { role_id } if *role_id == gate.role)
                && !gate.record()
            {
                return;
            }
        }
`;
if (contents.split(commit).length !== 2) throw new Error("Expected one delivery commit entry");
contents = contents.replace(commit, commit + seam);
writeFileSync(path, contents);
JS
git diff "$base" -- "$dispatch" "$stop" "$mail"
result=0
red_case a_stop_that_arrives_before_the_record_uses_the_recorded_mail_count \
    'Stop counted the letter it just received' || result=1
"${cargo_test[@]}" -- "$cases::a_stop_after_the_record_needs_no_delivery_wait" --exact || result=1
git restore --source=HEAD --worktree -- "$dispatch" "$stop" "$mail"

node --input-type=module - "$mail" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const path = process.argv[2];
const contents = readFileSync(path, "utf8");
const original = "        .filter(|mail| reach(service, store, mail) != TaskMailDeliveryReach::Waiting)";
if (contents.split(original).length !== 2) throw new Error("Expected one unread filter");
const mutant = `${original}
        .filter(|mail| {
            let holder = TaskHolder::Role { role_id: role.to_owned() };
            let inbox = Inbox { project_id: &mail.project_id, holder: &holder, task_id: None };
            service.mail.claims.held(store, inbox).is_ok_and(|ids| !ids.contains(&mail.id))
        })`;
writeFileSync(path, contents.replace(original, mutant));
JS
git diff -- "$mail"
red_case a_stop_counts_a_letter_when_the_claim_drops_without_a_record \
    'the open claim hid queued mail' || result=1
red_case a_stop_answers_with_the_letter_when_the_claim_outlasts_the_bound \
    'the timed-out claim hid queued mail' || result=1

if [[ $result -eq 0 ]]; then
    printf '%s\n' 'All deliberate reds reached their named assertions.'
fi
exit "$result"
