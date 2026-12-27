# Each half takes one part of the two lines away, chosen by ARM.
d='crates/ade-core/src/'
def r(p,a,b):
    s=open(p).read(); assert s.count(a)==1,(p,s.count(a),a); open(p,'w').write(s.replace(a,b))
has=lambda n:'std::env::var("ARM").is_ok_and(|arm| arm == "%s")'%n
m=d+'pty/lifecycle/managed_plan.rs'
r(m,'is_some_and(|(asked, ended)| asked > ended);','is_some_and(|(asked, ended)| asked > ended);\n    let after = after || '+has('any_room')+';')
r(m,'if asked.zip(ended).is_none_or(|(asked, ended)| asked <= ended) {','if '+has('never_room')+' || !'+has('any_room')+' && asked.zip(ended).is_none_or(|(asked, ended)| asked <= ended) {')
r(d+'accounts/limits.rs','        if verdict(&row) == before && !store.stopped_at_limit_between(&id, asked, at)? {','        if '+has('not_told')+' || verdict(&row) == before && ('+has('not_first')+' || !store.stopped_at_limit_between(&id, asked, at)?) {')
r(d+'events/mod.rs','            room: terminal.limit_room,','            room: terminal.limit_room && !'+has('not_compared')+',')
r(d+'wire/terminals.rs','            self.limit_room = false;','            self.limit_room &= '+has('not_filtered')+';')

q='crates/ade-core/src/pty/mod.rs'
r(q,'generation.terminal_id == terminal.id\n','('+has('any_tab')+' || generation.terminal_id == terminal.id)\n')
