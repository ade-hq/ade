def edit(p, old, new, before=False):
    s = open(p).read()
    assert s.count(old) == 1, (p, old[:60], s.count(old))
    open(p, 'w').write(s.replace(old, new + old if before else new))

edit('crates/ade-core/src/supervisor/duty.rs', '''    Ok(match kept_try_waits(service, store, episode, &left)? {
        Some(("limit", Some(until))) if until > now() => Some((left, until)),''', '''    {
        let row = store.account(&left.account)?;
        let reading = row.as_ref().and_then(|row| row.account.limits.as_ref());
        eprintln!(
            "WHY gate now {} reset {} read {:?} verdict {:?} room-since-reset {} waits {:?}",
            now(),
            left.reset,
            reading.map(|one| one.read_at.clone()),
            reading.map(|one| one.verdict),
            room_since(service, store, episode, &left)?,
            kept_try_waits(service, store, episode, &left)?
        );
    }
''', True)
road = 'crates/ade-core/src/pty/lifecycle/roles/recovery.rs'
edit(road, '        use super::super::{handovers, managed_plan};\n', '        eprintln!("WHY successor step reached");\n', True)
