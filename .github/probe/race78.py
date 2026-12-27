"""One case of group 78, run alone, in the form that `mode` names. Never merged."""
import os, pathlib, subprocess, sys

FILE = pathlib.Path("crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/orderly_stop/after_reset/in_settings.rs")
NAME = ("ipc::control::tests::account_plan::standing::stopped_work::orderly_stop::after_reset::in_settings::"
        "a_task_at_a_limit_is_not_said_to_go_on_by_itself_where_the_settings_name_another_payer")
ALL = "    for names in payers.into_iter().chain([Some(Names::Token), None]) {\n"
NONE_ONLY = "    for names in payers.into_iter().take(0).chain([None]) {\n"
PRESS = '        let args = json!({"role_id": role.id, "expect_generation": 1, "session": "resume",\n'
ADEHQ_FIRST = '''        // Probe only: the order is forced, adehq starts first.
        wait("adehq's own start", || {
            let made = "SELECT count(*) FROM generations WHERE terminal_id = ?1 AND n = 2";
            let db = team.core.db();
            let terminal = [role.terminal["id"].as_str()];
            let count = db.query_row(made, terminal, |row| row.get::<_, i64>(0)).unwrap();
            (count == 1).then_some(())
        })
        .await;
        {
            let db = team.core.db();
            let rows = "SELECT json_object('kind', kind, 'reason', reason, 'cause', cause,
                        'source', source, 'to', to_generation, 'episode', episode_id)
                        FROM recovery_history ORDER BY seq";
            let mut query = db.prepare(rows).unwrap();
            for row in query.query_map([], |row| row.get::<_, String>(0)).unwrap() {
                println!("probe: {}", row.unwrap());
            };
        }
'''
WRITE = "        five_hour(&team.core, &team.pair.first, (2, far_reset()), looked);\n"
LOOK = '        let looked = wait("adehq\'s look at the limit", looked_at).await;\n'
ASSERT = '        assert_eq!(looked_at(), Some(looked), "{names:?}: adehq looked again");\n'
# Probe only: the episode and its account, after the look and after the passes of each round.
ROW = '''
fn probe_row(core: &Core, when: String) {
    let db = core.db();
    let rows = "SELECT json_object('state', e.state, 'reason', e.wait_reason,
                'checked_at', e.checked_at, 'due_at', e.due_at, 'generation', e.current_generation,
                'updated_at', a.updated_at, 'read_at', r.read_at)
                FROM recovery_episodes e LEFT JOIN accounts a ON a.id = e.account_id
                LEFT JOIN account_readings r ON r.account_id = e.account_id";
    let mut query = db.prepare(rows).unwrap();
    for row in query.query_map([], |row| row.get::<_, String>(0)).unwrap() {
        println!("probe: {when} {}", row.unwrap());
    };
}
'''
ROWS = [(LOOK, LOOK + '        probe_row(&team.core, format!("{names:?} look"));\n'),
        (ASSERT, '        probe_row(&team.core, format!("{names:?} passes"));\n' + ASSERT)]

# mode: (changes, what the run has to say). Each runs three times.
ROUNDS = 3
MODES = {
    "forced": ([(ALL, NONE_ONLY), (PRESS, ADEHQ_FIRST + PRESS)],
               ['"code":"generation_mismatch"', '"current":2', "0 passed; 1 failed"]),
    "no-write": ([(ALL, NONE_ONLY), (WRITE, "")], ['"reason":"vendor_limit_reached"', "0 passed; 1 failed"]),
    "read-now": ([(ALL, NONE_ONLY), (WRITE, WRITE.replace("looked);", "now());"))],
                 ["adehq looked again", "0 passed; 1 failed"]),
    "mended": ([], ["probe: Some(Key) passes", "probe: Some(Token) passes", "probe: None passes",
                    "1 passed; 0 failed"]),
}


def changed(text, changes):
    for old, new in changes:
        assert text.count(old) == 1, old
        text = text.replace(old, new)
    return text


def main(mode):
    changes, needed = MODES[mode]
    rounds = ROUNDS
    text = FILE.read_text(encoding="utf-8")
    # The forced order runs on the commits before the mend, which have no look to print.
    if mode != "forced":
        text = changed(text, ROWS + changes) + ROW
    else:
        text = changed(text, changes)
    FILE.write_text(text, encoding="utf-8", newline="\n")
    bad = 0
    for number in range(1, rounds + 1):
        command = ["cargo", "test", "--locked", "-p", "ade-core", "--features", "sandbox", "--lib",
                   "--", "--exact", NAME, "--nocapture"]
        done = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=os.environ)
        text = done.stdout.decode("utf-8", "replace")
        missing = [one for one in needed if one not in text]
        lines = text.split("\n")
        for at, line in enumerate(lines):
            if line.startswith(("probe: ", "test result: ok. 1 ", "test result: FAILED", "Some(", "None: ")):
                print(line[:400])
            if line.startswith("thread '") and "panicked at" in line:
                print("\n".join(one[:600] for one in lines[at : at + 5]))
        if missing:
            bad += 1
            print(text[-6000:])
        print(f"{mode}, round {number} of {rounds}: {'as expected' if not missing else f'NOT as expected, missing {missing}'}", flush=True)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.exit(main(sys.argv[1]))
