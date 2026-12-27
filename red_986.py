"""One switch for each road of ADE-986: with RED=<name> the road goes as before the change."""
import re
B='crates/ade-core/src/'
def edit(path,old,new):
    text=open(B+path,encoding='utf-8',newline='').read()
    assert text.count(old)==1,(path,old,text.count(old))
    open(B+path,'w',encoding='utf-8',newline='').write(text.replace(old,new,1))
edit('lib.rs','mod accounts;\n','''mod accounts;
pub(crate) fn red(name: &str) -> bool {
    std::env::var("RED").is_ok_and(|red| red == name)
}
''')
edit('supervisor/continuation.rs','|| paid_elsewhere(self, &account, open.0, open.1).is_some())','|| (!crate::red("line") && paid_elsewhere(self, &account, open.0, open.1).is_some()))')
edit('pty/lifecycle/gates.rs','&& super::moves::paid_elsewhere(service, account, session, cwd).is_none()','&& (crate::red("command") || super::moves::paid_elsewhere(service, account, session, cwd).is_none())')
edit('pty/lifecycle/roles_approval.rs','match super::moves::paid_elsewhere(service, &account, None, cwd) {','match super::moves::paid_elsewhere(service, &account, None, cwd).filter(|_| !crate::red("start")) {')
edit('pty/lifecycle/roles.rs','''&& super::moves::paid_elsewhere(service, &record, session, cwd)
                                        .is_none()''','''&& (crate::red("itself") || super::moves::paid_elsewhere(service, &record, session, cwd)
                                        .is_none())''')
edit('pty/lifecycle/roles.rs','before.is_some_and(|before| before.brought_back)','!crate::red("handed") && before.is_some_and(|before| before.brought_back)')
edit('pty/lifecycle/roles/window_close.rs','generation.brought_back = true','generation.brought_back = !crate::red("mark")')
edit('pty/lifecycle/queued_dispatch.rs','if !super::managed_plan::is_person(principal)\n','if !crate::red("task") && !super::managed_plan::is_person(principal)\n')
edit('pty/brought_back.rs','if !adapter.brought_back || process.person_wrote() {','if crate::red("letters") || !adapter.brought_back || process.person_wrote() {')
edit('agents/managed.rs','&& !(self.transport.others_kept && turn.of_others())','&& (crate::red("queue") || !(self.transport.others_kept && turn.of_others()))')
edit('accounts/billing_route.rs','found.push(claude_config(home, "remote-settings.json"));','if !crate::red("server") { found.push(claude_config(home, "remote-settings.json")); }')
edit('accounts/billing_route.rs','''fn in_file(kind: Kind, path: &Path) -> NoPlan {
''','''fn in_file(kind: Kind, path: &Path) -> NoPlan {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    if crate::red("leak_answer") {
        return NoPlan::Named(PaidElsewhere { kind, path: Some(text), variable: None });
    }
    if crate::red("leak_file") {
        std::fs::write(path.with_extension("log"), &text).unwrap();
    }
''')
edit('accounts/moves.rs','''        match shown.err()? {
            NoPlan::Named(named) => Some(named),''','''        if crate::red("leak_trace") {
            let text = std::fs::read_to_string(row.canonical.as_path().join("settings.json"));
            self.trace(Box::leak(text.unwrap_or_default().into_boxed_str()));
        }
        match shown.err()? {
            NoPlan::Named(named) => Some(named),''')
edit('accounts/billing_route.rs','|| selected_profile(&config).is_some_and(|profile| {','|| selected_profile(&config).filter(|_| !crate::red("profile")).is_some_and(|profile| {')
edit('pty/standing.rs','let named = paid_elsewhere(service, &record, Some(&session), cwd.as_path());','let named = paid_elsewhere(service, &record, Some(&session), cwd.as_path()).filter(|_| !crate::red("row"));')
