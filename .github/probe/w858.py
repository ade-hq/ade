# Probe only: prints along the way of two cases. An anchor that is not there is said.
def put(p, anchor, new, where='after'):
    s = open(p, encoding='utf-8').read()
    if s.count(anchor) != 1:
        print('NO ANCHOR', p, repr(anchor[:70]), s.count(anchor))
        return
    text = anchor + new if where == 'after' else new + anchor if where == 'before' else new
    open(p, 'w', encoding='utf-8', newline='').write(s.replace(anchor, text))

src = 'crates/ade-core/src/'
duty = src + 'supervisor/duty.rs'
put(duty, '        .recover_role(service, store, &episode, &op_id, duty);\n', '''    eprintln!("WAY {} attempt: {} (attempts {}, account {:?})", crate::supervisor::now(), match &result {
        Attempt::Later => "later".to_owned(),
        Attempt::Started { .. } => "started".to_owned(),
        Attempt::Wait { reason, .. } => format!("wait {reason}"),
        Attempt::GiveUp(reason) => format!("give up {reason}"),
        Attempt::Cancel(reason) => format!("cancel {reason}"),
        Attempt::Failed(reason) => format!("failed {reason}"),
    }, episode.attempts, episode.account_id);
''')
rec = src + 'pty/lifecycle/roles/recovery.rs'
put(rec, '        let account = if by_time {\n', '''        eprintln!("WAY {} current account {} by_time {by_time} unaskable {}", now(), account.account.id, duty::cannot_be_asked(&account));
''', 'before')
put(rec, '        let mut unanswered = false;\n        let mut fetch', '''        eprintln!("WAY {} successor: left proven by time {by_time:?}, spare {}, excluded {excluded:?}", now(), spare.is_some());
''', 'before')
put(rec, '            let proven = by_time.as_deref() == Some(account.account.id.as_str());\n', '''            eprintln!("WAY {} picked {} proven {proven} unaskable {} method {:?}", now(), account.account.id, duty::cannot_be_asked(&account), account.account.sign_in.method);
''')
put(rec, '                asked_at = Some(at);\n', '''                eprintln!("WAY {} told {told:?}", now());
''')
gates = src + 'pty/lifecycle/gates.rs'
put(gates, '    Ok(named || told.is_some_and(|at| at > now()))\n', '''    eprintln!("WAY {} reset_brings_back for {}: named {named}, told {told:?}", now(), account.account.id);
    Ok(named || told.is_some_and(|at| at > now()))
''', 'instead')
