d='crates/ade-core/src/pty/lifecycle/'
def r(p,a,b):
    s=open(p).read(); assert s.count(a)==1,(p,s.count(a),a); open(p,'w').write(s.replace(a,b))
has=lambda n:'std::env::var("ARM").is_ok_and(|arm| arm.split(\'+\').any(|one| one == "%s"))'%n
m=d+'managed_plan.rs'; k=d+'managed_plan/kept_off.rs'
# without (a): the stop says nothing
r(m,"""    let Some(stop) = adapter.and_then(|adapter| adapter.binding.gate_stop) else {""","""    let Some(stop) = adapter
        .and_then(|adapter| adapter.binding.gate_stop)
        .filter(|_| !"""+has('no_stop')+""")
    else {""")
r(m,'reset.is_none_or(|reset| reset <= now())','!'+has('no_reset')+' && reset.is_none_or(|reset| reset <= now())')
r(m,'is_some_and(|(asked, ended)| asked > ended);','is_some_and(|(asked, ended)| asked > ended);\n    let after = !'+has('room_never')+' && (after || '+has('room_always')+');')
r(m,'if stop.gate == gate::GateKind::VendorLimit {','if stop.gate == gate::GateKind::VendorLimit && !'+has('no_vendor')+' {')
r(m,"""        read.unwrap_or_else(now),
        i64::MAX,""","""        if """+has('grows_old')+""" { now() } else { read.unwrap_or_else(now) },
        if """+has('grows_old')+""" { 300_000 } else { i64::MAX },""")
# without (b): the first try counts / the bound of one more is gone / the words stay
r(k,'        if given.as_ref() != Some(&program) {','        if !'+has('no_second')+' && ('+has('no_bound')+' || given.as_ref() != Some(&program)) {')
r(k,'    if answered.is_empty() {','    if answered.is_empty() || '+has('words_stay')+' {')
# the forced order of the case that started nobody
r(d+'gates.rs','        if gated {\n            let _ = service.read_account_limits(account);','''        if gated {
            let first = (store.lock().expect("store poisoned").account(account))
                .is_ok_and(|row| row.is_some_and(|row| row.account.label == "first"));
            if first && '''+has('order')+''' {
                let began = std::time::Instant::now();
                while began.elapsed() < std::time::Duration::from_secs(30)
                    && self.all().iter().any(|session| {
                        session.running().is_some_and(|process| {
                            let store = store.lock().expect("store poisoned");
                            GateTarget::read(&store, &session.id, process.generation)
                                .is_ok_and(|target| target.is_some_and(|one| one.account == account))
                        })
                    })
                {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                eprintln!("FORCED ORDER: the check of first asks after its agent has ended, {} ms", began.elapsed().as_millis());
            }
            let _ = service.read_account_limits(account);''')
