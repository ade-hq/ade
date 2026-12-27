import re
d='crates/ade-core/src/pty/lifecycle/'
def r(p,a,b):
    s=open(p).read(); assert s.count(a)==1,(p,s.count(a),a); open(p,'w').write(s.replace(a,b))
on=lambda n:'std::env::var("ARM").is_ok_and(|arm| arm.split(\'+\').any(|one| one == "%s"))'%n
# the forced order: the check of the first account saw its agent running, and asks once that has ended
r(d+'gates.rs','        if gated {\n            let _ = service.read_account_limits(account);','''        if gated {
            let first = (store.lock().expect("store poisoned").account(account))
                .is_ok_and(|row| row.is_some_and(|row| row.account.label == "first"));
            if first && '''+on('order')+''' {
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
# every way out of the try without a word names its line
p=d+'moves.rs'; L=open(p).read().split('\n'); on_=False; n=0
for i,l in enumerate(L):
    if 'fn move_at_boundary(' in l: on_=True
    if on_ and l=='    }': break
    if on_ and 'return Ok(false);' in l:
        L[i]=l.replace('return Ok(false);','{ eprintln!("SILENT EXIT, moves.rs:%d"); return Ok(false); }'%(i+1)); n+=1
assert n==18,n
open(p,'w').write('\n'.join(L))
# arm 'source': the stop of the agent itself says that its account is at the limit
r(p,'                    if !managed_plan::source_blocked(','''                    let its_stop = adapter.binding.gate_stop.as_ref().and_then(|stop| {
                        stop.resets_at.as_deref().and_then(parse_limit_timestamp)
                    });
                    let still = '''+on('source')+''' && its_stop.is_some_and(|until| until > now());
                    if !still && !managed_plan::source_blocked(''')
# arm 'again': a try without a word does not use up the change of the program
r(p,'''                        .move_at_boundary(&service, &store, &id, generation, boundary)
                        .map(drop)''','''                        .move_at_boundary(&service, &store, &id, generation, boundary)
                        .map(|moved| {
                            if !moved && '''+on('again')+''' {
                                managed_plan::kept_off::again(&service, &id, generation);
                            }
                        })''')
open(d+'managed_plan/kept_off.rs','a').write('''
pub(in crate::pty::lifecycle) fn again(service: &Service, terminal: &str, generation: u64) {
    let mut kept_off = service.pty.kept_off.lock().expect("kept off poisoned");
    kept_off.programs.remove(&(terminal.to_owned(), generation));
}
''')
