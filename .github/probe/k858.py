# Probe only: prints along the way of the kept try. An anchor that is not there is said.
def put(p, anchor, new, where='after'):
    s = open(p, encoding='utf-8').read()
    if s.count(anchor) != 1:
        print('NO ANCHOR', p, repr(anchor[:70]), s.count(anchor))
        return
    text = anchor + new if where == 'after' else new + anchor if where == 'before' else new
    open(p, 'w', encoding='utf-8', newline='').write(s.replace(anchor, text))

src = 'crates/ade-core/src/'
duty = src + 'supervisor/duty.rs'
rec = src + 'pty/lifecycle/roles/recovery.rs'
put(duty, '        .recover_role(service, store, &episode, &op_id, duty);\n', '''    eprintln!("WAY {} attempt: {} (attempts {}, account {:?})", crate::supervisor::now(), match &result {
        Attempt::Later => "later".to_owned(),
        Attempt::Started { .. } => "started".to_owned(),
        Attempt::Wait { reason, until, .. } => format!("wait {reason} {until:?}"),
        Attempt::GiveUp(reason) => format!("give up {reason}"),
        Attempt::Cancel(reason) => format!("cancel {reason}"),
        Attempt::Failed(reason) => format!("failed {reason}"),
    }, episode.attempts, episode.account_id);
''')
put(duty, '    let proof = reset_proof(service, store, episode, &bound.account, since)?;\n', '''    eprintln!("WAY {} left {} since {since} reset {} proof {}", now(), bound.account, bound.reset, match &proof {
        ResetProof::Reading(_) => "reading",
        ResetProof::Time { .. } => "time",
        ResetProof::Spent => "spent",
        ResetProof::Not => "not",
    });
    if let Some(row) = store.account(&bound.account)? {
        eprintln!("WAY left read_at {:?} state {:?} method {:?} unaskable {}", row.account.limits.as_ref().map(|r| &r.read_at), row.account.sign_in.state, row.account.sign_in.method, cannot_be_asked(&row));
    }
''')
put(rec, '        let account = if by_time {\n', '''        eprintln!("WAY {} current account {} by_time {by_time} unaskable {}", now(), account.account.id, duty::cannot_be_asked(&account));
''', 'before')
put(rec, '        let mut unanswered = false;\n        let mut fetch', '''        eprintln!("WAY {} successor: left proven by time {by_time:?}, spare {}, excluded {excluded:?}", now(), spare.is_some());
''', 'before')
put(rec, '            let proven = by_time.as_deref() == Some(account.account.id.as_str());\n', '''            eprintln!("WAY {} picked {} proven {proven} unaskable {} method {:?}", now(), account.account.id, duty::cannot_be_asked(&account), account.account.sign_in.method);
''')
put(rec, '                asked_at = Some(at);\n', '''                eprintln!("WAY {} told {told:?}", now());
''')
put(rec, '                Err(cause) if cause.code == ErrorCode::NoAccount => {\n', '''                    eprintln!("WAY {} no account: {:?}", now(), cause.details);
''')

# What the attempt takes the left account to be, and when the reset came.
put(rec, '        // The last try does not go to another account behind a reset that nothing has proven.\n', '''        {
            let guard = store.lock().expect("store poisoned");
            let found = duty::left_bound(&guard, episode).map_err(store_failure)?;
            eprintln!("WAY {} left found {:?}, taken {}, plan {:?}, state {:?} wait {:?} due {:?} generation {} current {}", now(),
                found.map(|l| (l.account, l.reset)), left.is_some(), exact.plan.as_ref().map(|p| p.plan.auto_move),
                episode.state, episode.wait_reason, episode.wait_due_at, episode.generation, episode.current_generation);
        }
''', 'before')
own = src + 'ipc/control/tests/account_plan/standing/stopped_work/own_stops.rs'
put(own, '    let came = reset_comes(core, reset);\n', '''    eprintln!("WAY {came} reset came, was {reset}");
''')
keys = src + 'ipc/control/tests/account_plan/standing/stopped_work/own_stops/announced_reset/keys.rs'
put(keys, '            signs_in(&core, &pair.first, method).await;\n', '''            eprintln!("WAY {} signed in", now());
''')
put(keys, '            works_again(&core);\n            signs_in', '''            eprintln!("WAY {} tries spent", now());
''', 'before')
