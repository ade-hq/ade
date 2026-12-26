# An ordered log of one scene: who woke the attempt, the question, its answer, the admission, the process.
def sub(p, a, b, n=1):
    s = open(p, encoding="utf-8", newline="").read()
    assert s.count(a) == n, (p, a[:70], s.count(a))
    open(p, "w", encoding="utf-8", newline="").write(s.replace(a, b))
C = "crates/ade-core/src/"
D = C + "supervisor/duty.rs"
O = "crate::supervisor::duty::order"
s = open(D, encoding="utf-8", newline="").read()
s += '''
#[cfg(test)]
pub(crate) static ORDER: Mutex<Vec<(i64, String)>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn order(line: String) {
    let mut lines = ORDER.lock().expect("order poisoned");
    let at = now();
    lines.push((at, line));
}
'''
open(D, "w", encoding="utf-8", newline="").write(s)
sub(D, """        if episode.state == EpisodeState::Waiting && concerns(store, &episode) {
            episode.due_at = Some(at);""", """        if episode.state == EpisodeState::Waiting && concerns(store, &episode) {
            #[cfg(test)]
            order(format!("woken by {}", std::panic::Location::caller()));
            episode.due_at = Some(at);""")
sub(D, "pub(crate) fn look_again_waiting(", "#[track_caller]\npub(crate) fn look_again_waiting(")
R = C + "pty/lifecycle/roles/recovery.rs"
sub(R, """        let mut seen = None;
        let mut done = self.recover_role_inner(""", """        let mut seen = None;
        #[cfg(test)]
        crate::supervisor::duty::order(format!(
            "attempt begins: attempts {}, waits for {:?} until {:?}, due {:?}",
            episode.attempts, episode.wait_reason, episode.wait_due_at, episode.due_at
        ));
        let mut done = self.recover_role_inner(""")
sub(R, """        let attempt = or_sign_in(store, episode, attempt, &mut seen);
""", """        let attempt = or_sign_in(store, episode, attempt, &mut seen);
        #[cfg(test)]
        crate::supervisor::duty::order(match &attempt {
            Attempt::Wait { reason, .. } => format!("attempt ends: waits for {reason}"),
            Attempt::Started { target, .. } => format!("attempt ends: started generation {target}"),
            Attempt::Failed(why) => format!("attempt ends: failed {why}"),
            Attempt::GiveUp(why) => format!("attempt ends: gives up {why}"),
            Attempt::Cancel(why) => format!("attempt ends: cancelled {why}"),
            Attempt::Later => "attempt ends: later".into(),
        });
""")
sub(R, """        let word = service.require_plan_word(&account, row.cwd_canonical.as_path())?;
""", """        let word = service.require_plan_word(&account, row.cwd_canonical.as_path());
        #[cfg(test)]
        crate::supervisor::duty::order(match &word {
            Ok(word) => format!("admission on {}: its word {word:?}", self.account_id),
            Err(_) => format!("admission on {}: no word counts", self.account_id),
        });
        let word = word?;
""")
Q = C + "accounts/claude_question.rs"
sub(Q, """            && let Some(live) = self.accounts.signed_in.against(row, cwd, interval)
        {
            return live;
        }
        let turn = turn.or_else(|| self.turn_before_start(row));""", """            && let Some(live) = self.accounts.signed_in.against(row, cwd, interval)
        {
            #[cfg(test)]
            crate::supervisor::duty::order(format!("no question for {}: a kept answer against it", row.account.id));
            return live;
        }
        let turn = turn.or_else(|| self.turn_before_start(row));""")
sub(Q, """        if let Some(live) = self.accounts.signed_in.since(row, cwd, due) {
            return live;
        }""", """        if let Some(live) = self.accounts.signed_in.since(row, cwd, due) {
            #[cfg(test)]
            crate::supervisor::duty::order(format!("no question for {}: another's answer came meanwhile", row.account.id));
            return live;
        }""")
sub(Q, """        let asked = now();
        let live = self.live_status(row, cwd, turn);
        let live = self.note_sign_in(row, cwd, live, asked);
        self.store_lost_sign_in(row, &live);""", """        let asked = now();
        #[cfg(test)]
        crate::supervisor::duty::order(format!("question put to {}", row.account.id));
        let live = self.live_status(row, cwd, turn);
        #[cfg(test)]
        crate::supervisor::duty::order(match &live {
            Live::SignIn(told) => format!("{} answered: {:?} {:?}", row.account.id, told.state, told.method),
            Live::Nobody => format!("{} answered: nobody", row.account.id),
            Live::NoAnswer => format!("{} given up: no answer", row.account.id),
        });
        let live = self.note_sign_in(row, cwd, live, asked);
        self.store_lost_sign_in(row, &live);""")
T = C + "ipc/control/tests.rs"
sub(T, """                    let method = named.and_then(|named| fs::read_to_string(named).ok());
                    if method.is_some() {""", """                    let method = named.and_then(|named| {
                        let read = fs::read_to_string(named);
                        crate::supervisor::duty::order(format!("client called, auth status in {home:?}: its file says {read:?}"));
                        read.ok()
                    });
                    if method.is_some() {""")
sub(T, """                let input_bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                send.send(Launch {""", """                let input_bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                crate::supervisor::duty::order(format!("PROCESS of the working client started in {:?}", ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"))));
                send.send(Launch {""")
P = C + "ipc/control/tests/account_plan/standing/stopped_work/own_stops"
sub(P + ".rs", """                was_asked(home.as_deref(), "claude.ai");
""", """                was_asked(home.as_deref(), "claude.ai");
                crate::supervisor::duty::order(format!("failing client called, auth status in {home:?}"));
""")
sub(P + ".rs", """                    let mut seen = seen.lock().unwrap();
                    seen.push(home);
                    seen.len()""", """                    crate::supervisor::duty::order(format!("process of the failing client started in {home:?}"));
                    let mut seen = seen.lock().unwrap();
                    seen.push(home);
                    seen.len()""")
W = P + "/announced_reset/signed_outside.rs"
s = open(W, encoding="utf-8", newline="").read()
i = s.index("async fn a_try_woken_before_the_announced_reset"); j = s.index("\n}\n", i) + 3
body = '''async fn a_try_woken_before_the_announced_reset_starts_no_key_that_only_the_client_knows() {
    use crate::supervisor::duty::{ORDER, order};
    let times: usize = std::env::var("REPEATS").unwrap().parse().unwrap();
    let mut wrong = 0;
    for n in 1..=times {
        ORDER.lock().unwrap().clear();
        let begun = Instant::now();
        let (core, pair, _worker, reset, _) = tries_spent_on_the_second_account().await;
        order(format!("scene: three tries are written off; first {}, second {}", pair.first.id, pair.second.id));
        never_asked_by(&core, &pair.second, Unasked::Plan);
        order("scene: nobody asks the second account for limits".into());
        works_after_the_failed_tries(&core).await;
        order("scene: the client works again".into());
        client_says(&pair.second, "silent");
        order("scene: THE CLIENT IS SILENT".into());
        under_lock(&core, || looks_again(&core));
        order("scene: woken by the case".into());
        let mut started = wait("the question of this try, or its start", || {
            if let Ok(launch) = core.launches.try_recv() {
                return Some(Some(launch));
            }
            (questions(&pair.second) > 0).then_some(None)
        })
        .await;
        if started.is_none() {
            two_looks(&core).await;
            tokio::time::sleep(Duration::from_secs(2)).await;
            started = core.launches.try_recv().ok();
        }
        assert!(now() < reset, "the reset has not come");
        let bad = started.is_some();
        wrong += usize::from(bad);
        eprintln!("ran: {n}: {} started, the file counts {} questions, {} ms", usize::from(bad), questions(&pair.second), begun.elapsed().as_millis());
        if bad || n == 1 {
            let lines = ORDER.lock().unwrap().clone();
            for (at, line) in lines {
                eprintln!("ran: order {n} {at} {line}");
            }
            for (at, method) in asked_since(&pair.second.home, 0) {
                eprintln!("ran: order {n} the client's own list: {at} {method}");
            }
            tells(&core, &format!("order {n}"));
        }
    }
    eprintln!("ran: SUM {times} scenes, {wrong} starts on a silent client");
    assert_eq!(wrong, 0);
}
'''
s = s[:i] + body + s[j:]
open(W, "w", encoding="utf-8", newline="").write(s)
