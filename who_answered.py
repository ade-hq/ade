"""Prints of ADE-911: which program answered who is signed in, for which question, and when."""
def edit(path, pairs):
    with open(path, encoding="utf-8", newline="") as file:
        text = file.read()
    for old, new in pairs:
        assert text.count(old) == 1, (path, text.count(old), old)
        text = text.replace(old, new)
    with open(path, "w", encoding="utf-8", newline="") as file:
        file.write(text)

A = "crates/ade-core/src/accounts/"
edit(A + "claude_question.rs", [
    ("""        // Another agent's question can have been answered while this one waited for the folder.
        if let Some(live) = self.accounts.signed_in.since(row, cwd, due) {
            return live;
        }
""", """        // Another agent's question can have been answered while this one waited for the folder.
        if let Some(live) = self.accounts.signed_in.since(row, cwd, due) {
            let word = self.accounts.signed_in.last(row, cwd).map(|told| (told.word.asked, told.word.at));
            eprintln!("ran: taken from another question: due {due}, its question and answer {word:?}, now {}", now());
            return live;
        }
"""),
    ("""        let live = self.live_status(row, cwd, turn);
        let live = self.note_sign_in(row, cwd, live, asked);
""", """        let live = self.live_status(row, cwd, turn);
        eprintln!("ran: asked for itself: due {due}, asked {asked}, answered {}, named the plan {}", now(),
            super::moves::of_the_plan(row, live.clone()).is_ok());
        let live = self.note_sign_in(row, cwd, live, asked);
"""),
])
edit(A + "sign_in.rs", [
    ("""        let program = self.claude_to_ask(&env)?;
        super::launch::apply_environment(&mut env, row);
""", """        let program = self.claude_to_ask(&env)?;
        eprintln!("ran: the program asked at {}: {program:?}", now());
        super::launch::apply_environment(&mut env, row);
"""),
])
edit("crates/ade-core/src/ipc/control/tests/account_plan/standing/signed_outside.rs", [
    ("""    fs::remove_file(core.root.path().join("bin/claude")).unwrap();
    let told = service.plan_pays_now(&row, &folder);
""", """    fs::remove_file(core.root.path().join("bin/claude")).unwrap();
    eprintln!("ran: the installed one is gone at {}", now());
    let told = service.plan_pays_now(&row, &folder);
    eprintln!("ran: told {told:?}, the package was asked {}", asked.load(Ordering::SeqCst));
"""),
])
