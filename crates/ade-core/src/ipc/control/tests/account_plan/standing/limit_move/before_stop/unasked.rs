//! An agent that stands at its limit, where the next account is one that Claude Code is not asked
//! about for its limits (docs/contracts/accounts.md 5.3). adehq moves the agent by itself, so it asks
//! all the same who pays there now.
use super::*;

/// Claude Code that is signed in on one account in the way that the case names, and by a plan on
/// every other.
struct SignedIn {
    here: PathBuf,
    method: &'static str,
    /// How often it was asked who is signed in on that account.
    asked: AtomicUsize,
}

impl SignedIn {
    fn install(core: &mut Core, here: &Account, method: &'static str) -> Arc<Self> {
        let client = Arc::new(Self {
            here: here.home.clone(),
            method,
            asked: AtomicUsize::new(0),
        });
        let (send, launches) = mpsc::channel();
        core.launches = launches;
        let double = client.clone();
        core.machine.register_program(
            core.root.path().canonicalize().unwrap().join("bin/claude"),
            Arc::new(move |ctx: ProcCtx, args| {
                let words: Vec<_> = args.iter().map(String::as_str).collect();
                match words.as_slice() {
                    ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                    ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                        let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                        let home = home.map(PathBuf::from);
                        let method = if home.as_ref() == Some(&double.here) {
                            double.asked.fetch_add(1, Ordering::SeqCst);
                            double.method
                        } else {
                            "claude.ai"
                        };
                        let status = json!({"authMethod": method, "configDirectory": home});
                        ctx.write_out(status.to_string().as_bytes()).unwrap();
                    }
                    _ if claude_answers::asked(&args) => claude_answers::numbers(&ctx),
                    _ => {
                        let session = args
                            .windows(2)
                            .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                            .unwrap()[1]
                            .clone();
                        let launch = Launch {
                            pid: ctx.pid(),
                            env: ctx.environment().clone(),
                            session,
                            args,
                            input_bytes: Default::default(),
                        };
                        send.send(launch).unwrap();
                        while let Ok(event) = ctx.next_event(true, BOUND) {
                            if matches!(event, Event::Eof | Event::Signal(_)) {
                                break;
                            }
                        }
                    }
                }
            }),
        );
        client
    }

    /// The next generation runs, or the core has said why there is none.
    async fn decided(&self, core: &Core, role: &Role) -> bool {
        let started = wait("a start or the reason why there is none", || {
            let started = terminal_generation(core, &role.terminal, 2).is_some();
            (started || !blocks(core, role).is_empty()).then_some(started)
        })
        .await;
        let (method, asked) = (self.method, self.asked.load(Ordering::SeqCst));
        println!("the client names {method}: started {started}, asked {asked} times");
        started
    }
}

/// An organisation's settings in the folder: Claude Code is never asked for its limits there.
fn of_an_organisation(account: &Account) {
    fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
}

/// Event: the person has signed the other account in with a key outside adehq, after its numbers were
/// read. Only the client knows it, and nobody is silent. The agent keeps its session here.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_agent_goes_from_its_limit_to_a_key_where_the_limits_are_not_asked() {
    for method in ["claude.ai", "api_key"] {
        let mut core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
        let mut role = worker(&core, &mut owner, &pair, "worker").await;
        of_an_organisation(&pair.second);
        let client = SignedIn::install(&mut core, &pair.second, method);
        play(&mut role, "menu_open", in_an_hour()).await;
        let started = client.decided(&core, &role).await;
        if method == "claude.ai" {
            assert!(started, "the plan pays there: {:?}", blocks(&core, &role));
            assert_resume(&last_launch(&core), &pair.second, &role.launch);
            continue;
        }
        assert!(!started, "no session starts there: a key pays");
        let key = (json!(pair.second.id), json!("billing_route_unknown"));
        assert_eq!(left_out(&core, &role).await, key);
        stays_where_it_is(&core, &role);
        assert_no_launch(&core);
    }
}

/// Event: the same, and that account holds another history of the session, so the work would go on
/// there in a new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_new_session_begins_from_a_limit_on_a_key_where_the_limits_are_not_asked() {
    for method in ["claude.ai", "api_key"] {
        let mut core = looks_often("");
        pack_git(&core, true);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut role = worker(&core, &mut owner, &pair, "worker").await;
        cannot_resume(&pair.second, &role.launch);
        of_an_organisation(&pair.second);
        let client = SignedIn::install(&mut core, &pair.second, method);
        rests_at_its_limit(&core, &pair, &mut role).await;
        let started = client.decided(&core, &role).await;
        if method == "claude.ai" {
            assert!(started, "the plan pays there: {:?}", blocks(&core, &role));
            let next = last_launch(&core);
            assert_home(&next, &pair.second);
            assert_ne!(next.session, role.launch.session);
            continue;
        }
        assert!(!started, "no session starts there: a key pays");
        let key = (json!(pair.second.id), json!("billing_route_unknown"));
        assert_eq!(left_out(&core, &role).await, key);
        assert_eq!(handovers(&core), 0, "a handover was begun");
        assert_no_launch(&core);
    }
}
