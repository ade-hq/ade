# Probe only: the case as it was, with the starts of the tab in its print.
p='crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/orderly_stop/silent_sign_in/under_way.rs'
s=open(p).read()
a='    println!("the press: {answer:?}, on the work: {after}");\n'
assert s.count(a)==1
s=s.replace(a,'''    let starts: String = (team.core.db())
        .query_row(
            "SELECT group_concat(n || ' ' || coalesce(json_extract(launch, '$.account_id'), '?') || ' '
                 || state || ' ' || coalesce(end_reason, '-'), '; ')
             FROM generations WHERE terminal_id = ?1",
            [terminal],
            |row| row.get(0),
        )
        .unwrap();
    println!("the press, first account {}, second {}, starts: {starts}, on the work: {after}",
        team.pair.first.id, team.pair.second.id);
''')
open(p,'w').write(s)
