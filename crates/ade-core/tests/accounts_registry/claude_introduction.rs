//! Who is signed in, asked of Claude Code where it is never asked for its limits (ADE-958, ADE-967,
//! accounts.md 1.5, rule 11). The first status of a build in a folder renews a sign-in that has run
//! out and loses it, and beside a client that was introduced there it renews nothing.

use std::{sync::MutexGuard, thread};

use super::*;
use crate::claude_answers;

/// What the core waits for a client here.
const WAIT: Duration = Duration::from_millis(1_500);
/// How soon a client sees that it may leave.
const LOOK: Duration = Duration::from_millis(10);
/// How long the core has to learn that a client has ended.
const LEARNS: Duration = Duration::from_millis(500);
/// How long an introduced client stays after its answer: a renewal in it is given up after 30 s. The
/// core counts this on the real clock.
const HOLD: Duration = Duration::from_secs(31);

/// What the introduced client does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Introduced {
    /// It answers and stays until its input is closed.
    Stays,
    /// It says nothing and stays.
    Hangs,
    /// It ends without an answer, as a build that knows no introduction.
    Ends,
    /// It answers, and ends as soon as another client runs beside it.
    LeavesEarly,
}

struct State {
    introduced: Introduced,
    /// A client that waits leaves when the case goes on to the next scene.
    scene: usize,
    /// The introduced clients that run, and those of them that have answered.
    running: usize,
    beside: usize,
    /// The sign-in has run out, and its renewal takes longer than a status waits.
    ran_out: bool,
    lost: bool,
    /// How long the introduced client takes for its answer. None: it answers at once.
    answers_after: Option<Duration>,
    /// How long after the answer of the introduced client a status ends. None: at once.
    status_ends: Option<Duration>,
    /// What the introduced client still has to do once its input is closed: the rest of a renewal.
    saves: Option<Duration>,
    /// When the introduced client gave its answer, and when its input was closed.
    answered: Option<Instant>,
    closed: Option<Instant>,
    log: Vec<&'static str>,
}

struct Claude(Mutex<State>);

impl Claude {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// The next scene, once every client of the one before has left.
    fn stands(&self, introduced: Introduced) {
        self.state().scene += 1;
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.state().running > 0 {
            assert!(Instant::now() < deadline, "waiting for the last client");
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(LEARNS);
        let mut state = self.state();
        state.introduced = introduced;
        state.log.clear();
    }

    fn log(&self) -> Vec<&'static str> {
        self.state().log.clone()
    }

    fn run(&self, ctx: &ProcCtx, args: &[String]) {
        let words: Vec<_> = args.iter().map(String::as_str).collect();
        match words.as_slice() {
            ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
            ["auth", "status"] => self.status(ctx),
            ["mcp", "serve"] => self.introduced(ctx),
            _ => panic!("unexpected Claude arguments: {words:?}"),
        }
    }

    fn status(&self, ctx: &ProcCtx) {
        let leaves = {
            let mut state = self.state();
            state.log.push("status");
            state.lost |= state.beside == 0 && state.ran_out;
            state.beside > 0 && state.introduced == Introduced::LeavesEarly
        };
        if leaves {
            while self.state().running > 0 && ctx.sleep(Duration::from_millis(10)).is_ok() {}
            let _ = ctx.sleep(LEARNS);
        }
        if let Some(ends) = self.status_ends() {
            while Instant::now() < ends {
                if !matches!(ctx.sleep(LOOK), Ok(None)) {
                    self.state().log.push("status cut");
                    return;
                }
            }
            self.state().log.push("status ended");
        }
        let lost = self.state().lost;
        let config = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
        let status = json!({
            "configDirectory": Path::new(config.unwrap()),
            "authMethod": if lost { "none" } else { "claude.ai" },
        });
        let _ = ctx.write_out(status.to_string().as_bytes());
        ctx.exit(u32::from(lost));
    }

    fn status_ends(&self) -> Option<Instant> {
        let state = self.state();
        Some(state.answered? + state.status_ends?)
    }

    fn introduced(&self, ctx: &ProcCtx) {
        let Ok(Event::Input(line)) = ctx.next_event(true, WAIT) else {
            return;
        };
        let request: Value = serde_json::from_slice(&line).unwrap();
        assert!(claude_answers::introduces(&request), "{request}");
        let (way, scene) = {
            let mut state = self.state();
            state.running += 1;
            (state.introduced, state.scene)
        };
        let answers = matches!(way, Introduced::Stays | Introduced::LeavesEarly);
        if answers {
            let late = self.state().answers_after;
            if late.is_some_and(|late| !matches!(ctx.sleep(late), Ok(None))) {
                return;
            }
            // It counts as introduced once it has answered. No status looks between the two.
            let mut state = self.state();
            claude_answers::introduced(ctx, &request);
            state.answered = Some(Instant::now());
            state.beside += 1;
            state.log.push("introduced");
        } else {
            // It was asked for it, and never answers.
            self.state().log.push("introduced");
        }
        while way != Introduced::Ends && !self.gone(way, scene) {
            match ctx.next_event(true, LOOK) {
                Ok(Event::Eof) => {
                    let mut state = self.state();
                    state.log.push("closed");
                    state.closed = Some(Instant::now());
                    let saves = state.saves;
                    drop(state);
                    if let Some(saves) = saves {
                        let saved = matches!(ctx.sleep(saves), Ok(None));
                        let word = if saved { "saved" } else { "cut" };
                        self.state().log.push(word);
                    }
                    break;
                }
                Ok(_) => {}
                Err(_) => {
                    self.state().log.push("cut");
                    break;
                }
            }
        }
        let mut state = self.state();
        state.running -= 1;
        state.beside -= usize::from(answers);
    }

    /// Whether a client that nobody has told to leave goes by itself.
    fn gone(&self, way: Introduced, scene: usize) -> bool {
        let state = self.state();
        state.scene != scene || way == Introduced::LeavesEarly && state.log.contains(&"status")
    }
}

/// A core with one Claude Code account in a folder that is never asked for its limits: on Windows
/// any, elsewhere one that a plan of an organisation has left its settings in.
fn account() -> (Fixture, Arc<Claude>, String) {
    let mut fx = Fixture::start("", true);
    let config = fx.core.client.paths.dirs().config.join("config.toml");
    let wait = WAIT.as_millis();
    fs::write(config, format!("vendor_command_timeout_ms = {wait}\n")).unwrap();
    fx.restart();
    let claude = Arc::new(Claude(Mutex::new(State {
        introduced: Introduced::Stays,
        scene: 0,
        running: 0,
        beside: 0,
        ran_out: false,
        lost: false,
        answers_after: None,
        status_ends: None,
        saves: None,
        answered: None,
        closed: None,
        log: Vec::new(),
    })));
    let double = claude.clone();
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| double.run(&ctx, &args)),
    );
    let home = fx.dir("never-asked");
    fs::write(home.join("remote-settings.json"), "{}").unwrap();
    let id = account_id(&fx.register("claude_code", &home)).to_owned();
    assert_eq!(stored(&mut fx, &id)["state"], "signed_in");
    (fx, claude, id)
}

fn stored(fx: &mut Fixture, id: &str) -> Value {
    let accounts = ok(fx.read("account.list", json!({"client": "claude_code"})));
    let accounts = accounts["accounts"].as_array().unwrap();
    let account = accounts.iter().find(|account| account["id"] == id);
    account.unwrap()["sign_in"].clone()
}

fn check(fx: &mut Fixture, id: &str) -> Value {
    fx.read("account.check_sign_in", json!({"account_id": id}));
    stored(fx, id)
}

/// The settings file that such a check names, and why.
fn in_the_way(fx: &mut Fixture, id: &str) -> Value {
    ok(fx.read("account.check_sign_in", json!({"account_id": id})))["settings"].clone()
}

fn names(fx: &Fixture, path: &Path, reason: &str) -> Value {
    let folder = fx.core.client.paths.canonicalize(path.parent().unwrap());
    let path = folder.unwrap().as_path().join(path.file_name().unwrap());
    json!({"path": path, "reason": reason})
}

/// Event: Claude Code was updated, the sign-in has run out, and the core asks who is signed in.
#[test]
fn a_question_who_is_signed_in_never_runs_without_an_introduced_client() {
    let (mut fx, claude, id) = account();
    let registered = claude.log();
    claude.stands(Introduced::Stays);
    claude.state().ran_out = true;
    let sign_in = check(&mut fx, &id);
    println!(
        "at the registration {registered:?}, then {:?}: {sign_in}",
        claude.log()
    );
    assert!(!claude.state().lost, "the status has lost the sign-in");
    assert_eq!(sign_in["state"], "signed_in");
    assert_eq!(registered, ["introduced", "status"]);
    assert_eq!(claude.log(), ["introduced", "status"]);

    // The next question goes beside the same client, whose input is still open.
    assert_eq!(check(&mut fx, &id)["state"], "signed_in");
    assert_eq!(claude.log(), ["introduced", "status", "status"]);
    assert_eq!(claude.state().beside, 1);
    claude.stands(Introduced::Stays);
}

/// Event: the same update, and the new build takes its time before it answers the introduction. The
/// status waits for that answer, not only for the client to run.
#[test]
fn a_question_who_is_signed_in_waits_for_a_slow_introduction() {
    let (mut fx, claude, id) = account();
    claude.stands(Introduced::Stays);
    {
        let mut state = claude.state();
        state.ran_out = true;
        state.answers_after = Some(Duration::from_millis(500));
    }
    let sign_in = check(&mut fx, &id);
    println!("{:?}: {sign_in}", claude.log());
    assert!(!claude.state().lost, "the status has lost the sign-in");
    assert_eq!(sign_in["state"], "signed_in");
    assert_eq!(claude.log(), ["introduced", "status"]);
    claude.stands(Introduced::Stays);
}

/// Event: the same update, and the folder in which the client would be introduced cannot be used,
/// since somebody has left a file there. Claude Code is installed, so the status would be its first
/// run: nobody is asked, and what is stored stays with its time.
#[test]
fn where_the_client_cannot_be_introduced_nobody_says_who_is_signed_in() {
    let (mut fx, claude, id) = account();
    claude.stands(Introduced::Stays);
    claude.state().ran_out = true;
    let before = stored(&mut fx, &id);
    let left = fx.core.client.paths.dirs().data.join("empty/left-here");
    fs::write(&left, "").unwrap();
    let after = check(&mut fx, &id);
    println!("{:?}: {after}", claude.log());
    assert!(!claude.state().lost, "the status has lost the sign-in");
    assert!(claude.log().is_empty(), "{:?}", claude.log());
    assert_eq!(after, before);

    fs::remove_file(left).unwrap();
    assert_eq!(check(&mut fx, &id)["state"], "signed_in");
    assert_eq!(claude.log(), ["introduced", "status"]);
    claude.stands(Introduced::Stays);
}

/// The time between the answer of the introduced client and the end of its input.
fn stayed(claude: &Claude) -> Duration {
    let deadline = Instant::now() + HOLD + Duration::from_secs(20);
    loop {
        let state = claude.state();
        if let (Some(answered), Some(closed)) = (state.answered, state.closed) {
            return closed - answered;
        }
        drop(state);
        assert!(Instant::now() < deadline, "the client was never let go");
        thread::sleep(LOOK);
    }
}

/// Event: the status has answered at once, and the client beside it is still in a slow renewal. It
/// stays for as long as such a renewal can take, and only then is its input closed.
#[test]
fn the_introduced_client_stays_its_whole_time_after_the_status_has_answered() {
    let (mut fx, claude, id) = account();
    claude.stands(Introduced::Stays);
    assert_eq!(check(&mut fx, &id)["state"], "signed_in");
    assert_eq!(claude.log(), ["introduced", "status"]);
    let stayed = stayed(&claude);
    println!("the client stayed {stayed:?}: {:?}", claude.log());
    assert!(stayed >= HOLD, "it was let go after {stayed:?}");
    assert_eq!(claude.log(), ["introduced", "status", "closed"]);
}

/// Event: the status takes longer than the client beside it has to stay. The core has long gone on
/// without its answer, but the client leaves only after it.
#[test]
fn the_introduced_client_does_not_leave_before_a_slow_status() {
    let (mut fx, claude, id) = account();
    claude.stands(Introduced::Stays);
    let ends = HOLD + Duration::from_secs(3);
    claude.state().status_ends = Some(ends);
    let before = stored(&mut fx, &id);
    assert_eq!(check(&mut fx, &id), before, "nobody has answered");
    let stayed = stayed(&claude);
    println!("the client stayed {stayed:?}: {:?}", claude.log());
    assert_eq!(
        claude.log(),
        ["introduced", "status", "status ended", "closed"]
    );
    assert!(stayed >= ends, "it was let go after {stayed:?}");
}

/// Event: the introduced client answers late, and the status beside it does not answer. A start that
/// waits for the two waits no longer than for one question.
#[test]
fn a_late_introduction_and_a_silent_status_share_the_time_of_one_question() {
    let (mut fx, claude, id) = account();
    claude.stands(Introduced::Stays);
    {
        let mut state = claude.state();
        state.answers_after = Some(Duration::from_secs(1));
        state.status_ends = Some(Duration::from_secs(4));
    }
    let before = stored(&mut fx, &id);
    let asked = Instant::now();
    fx.read("account.check_sign_in", json!({"account_id": id}));
    let took = asked.elapsed();
    println!("the check took {took:?}: {:?}", claude.log());
    assert_eq!(claude.log(), ["introduced", "status"]);
    assert_eq!(stored(&mut fx, &id), before, "nobody has answered");
    assert!(took < Duration::from_millis(2_100), "it took {took:?}");
}

/// Event: the core stops while it holds the introduced client. It closes the input at once instead of
/// waiting out the client's time, and waits for what the client still has to do: a status beside it,
/// and the rest of a renewal.
#[test]
fn a_stop_of_the_core_lets_the_introduced_client_go_and_waits_for_its_end() {
    let slow = Duration::from_secs(4);
    for (status_ends, saves, log) in [
        (None, None, &["introduced", "status", "closed"][..]),
        (
            None,
            Some(Duration::from_secs(3)),
            &["introduced", "status", "closed", "saved"],
        ),
        (
            Some(slow),
            None,
            &["introduced", "status", "status ended", "closed"],
        ),
    ] {
        let (mut fx, claude, id) = account();
        claude.stands(Introduced::Stays);
        {
            let mut state = claude.state();
            (state.status_ends, state.saves) = (status_ends, saves);
        }
        check(&mut fx, &id);
        let asked = Instant::now();
        fx.restart();
        let took = asked.elapsed();
        println!("{status_ends:?} {saves:?}: {took:?}, {:?}", claude.log());
        assert_eq!(claude.log(), log, "{status_ends:?} {saves:?}");
        assert!(took < HOLD / 2, "{status_ends:?} {saves:?}: {took:?}");
    }
}

/// Event: the introduced client gives no answer in time, or it ends too early. The answer is unknown:
/// nothing is asked without that client, what is stored stays with its time, and nobody is cut off.
#[test]
fn without_the_introduced_client_nobody_says_who_is_signed_in() {
    for (way, log) in [
        (Introduced::Ends, &["introduced"][..]),
        (Introduced::Hangs, &["introduced"]),
        (Introduced::LeavesEarly, &["introduced", "status"]),
    ] {
        let (mut fx, claude, id) = account();
        claude.stands(way);
        claude.state().ran_out = true;
        let before = stored(&mut fx, &id);
        let after = check(&mut fx, &id);
        println!("{way:?}: {:?}, {after}", claude.log());
        assert!(
            !claude.state().lost,
            "{way:?}: the status has lost the sign-in"
        );
        assert_eq!(claude.log(), log, "{way:?}");
        assert_eq!(after, before, "{way:?}");

        // The next question finds a client that stays.
        claude.stands(Introduced::Stays);
        let next = check(&mut fx, &id);
        assert_eq!(next["state"], "signed_in", "{way:?}");
        assert_ne!(next["checked_at"], before["checked_at"], "{way:?}");
        assert_eq!(claude.log(), ["introduced", "status"], "{way:?}");
        claude.stands(Introduced::Stays);
    }
}

/// Event: the same with the client that the other cases share, which counts these clients apart from
/// the questions and the statuses. Every check asks for one status, and the checks of one time share
/// the client.
#[test]
fn every_check_asks_for_one_status_beside_a_client_that_they_share() {
    let mut fx = Fixture::start("", true);
    let statuses = Arc::new(AtomicUsize::new(0));
    let counted = statuses.clone();
    let left = Arc::new(AtomicUsize::new(0));
    let leaves = left.clone();
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| {
            let words: Vec<_> = args.iter().map(String::as_str).collect();
            match words.as_slice() {
                ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                ["mcp", "serve"] => {
                    claude_answers::answer(&ctx);
                    leaves.fetch_add(1, Ordering::SeqCst);
                }
                _ => {
                    assert_eq!(words, ["auth", "status"]);
                    counted.fetch_add(1, Ordering::SeqCst);
                    let config = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                    let config = Path::new(config.unwrap());
                    let status = json!({"configDirectory": config, "authMethod": "claude.ai"});
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                }
            }
        }),
    );
    let home = fx.dir("counted");
    fs::write(home.join("remote-settings.json"), "{}").unwrap();
    let id = account_id(&fx.register("claude_code", &home)).to_owned();
    let registered = (
        claude_answers::introduced_in(&home),
        statuses.load(Ordering::SeqCst),
    );
    assert_eq!(registered, (1, 1), "at the registration");

    // It is still there, so the next check goes beside it.
    assert_eq!(check(&mut fx, &id)["state"], "signed_in");
    let beside = (
        claude_answers::introduced_in(&home),
        statuses.load(Ordering::SeqCst),
    );
    assert_eq!(beside, (1, 2), "at the check beside it");
    assert_eq!(left.load(Ordering::SeqCst), 0);

    // It leaves with the core, and the next core introduces its own.
    fx.restart();
    assert_eq!(left.load(Ordering::SeqCst), 1);
    assert_eq!(check(&mut fx, &id)["state"], "signed_in");
    let checked = (
        claude_answers::introduced_in(&home),
        statuses.load(Ordering::SeqCst),
    );
    assert_eq!(checked, (2, 3), "at the check of the next core");
}

/// Event: settings of an organisation or of the person name a key. The answer is known, and the client
/// would run the command that prints it, so none is started.
#[test]
fn settings_that_name_a_key_answer_without_a_client() {
    let (mut fx, claude, id) = account();
    let home = fx.dir("never-asked");
    for (file, settings, method) in [
        (
            "remote-settings.json",
            json!({"apiKeyHelper": "print a key"}),
            "api_key_helper",
        ),
        (
            "settings.json",
            json!({"apiKeyHelper": "print a key"}),
            "api_key_helper",
        ),
        (
            "settings.json",
            json!({"env": {"ANTHROPIC_API_KEY": "made-up"}}),
            "api_key",
        ),
    ] {
        claude.stands(Introduced::Stays);
        let before = fs::read(home.join(file)).ok();
        fs::write(home.join(file), settings.to_string()).unwrap();
        let sign_in = check(&mut fx, &id);
        println!("{file} {settings}: {:?}, {sign_in}", claude.log());
        assert_eq!(claude.log(), [""; 0], "{file}: a client was started");
        assert_eq!(sign_in["state"], "signed_in", "{file}");
        assert_eq!(sign_in["method"], method, "{file}");
        let named = in_the_way(&mut fx, &id);
        let reason = match method {
            "api_key" => "names_key",
            _ => "names_key_command",
        };
        assert_eq!(named, names(&fx, &home.join(file), reason), "{file}");
        match before {
            Some(before) => fs::write(home.join(file), before).unwrap(),
            None => fs::remove_file(home.join(file)).unwrap(),
        }
    }
    claude.stands(Introduced::Stays);
    assert_eq!(check(&mut fx, &id)["method"], "claude.ai");
    assert_eq!(claude.log(), ["introduced", "status"]);
    claude.stands(Introduced::Stays);
}

/// Event: the same in a folder that gets the question about the limits. That question reads no
/// settings and would name the plan, so the settings are read before it. The key itself is told to
/// nobody.
#[test]
fn a_key_in_the_settings_is_found_before_the_question_about_the_limits() {
    let (mut fx, claude, id) = account();
    let home = fx.dir("never-asked");
    fs::remove_file(home.join("remote-settings.json")).unwrap();
    let file = home.join("settings.json");
    for (settings, method, reason) in [
        (
            json!({"env": {"ANTHROPIC_API_KEY": "made-up-key"}}),
            "api_key",
            "names_key",
        ),
        (
            json!({"apiKeyHelper": "print made-up-key"}),
            "api_key_helper",
            "names_key_command",
        ),
    ] {
        claude.stands(Introduced::Stays);
        fs::write(&file, settings.to_string()).unwrap();
        let answer = fx.read("account.check_sign_in", json!({"account_id": id}));
        println!("{method}: {:?}, {answer}", claude.log());
        assert!(!answer.to_string().contains("made-up"), "{answer}");
        let told = ok(answer);
        assert_eq!(told["account"]["sign_in"]["method"], method);
        assert_eq!(told["settings"], names(&fx, &file, reason));
        assert_eq!(claude.log(), [""; 0], "{method}: a client was started");
    }
    claude.stands(Introduced::Stays);
}

/// Event: such settings are there and cannot be read. Nobody knows what they name, so no client is
/// started, and what is stored stays with its time.
#[test]
fn settings_that_cannot_be_read_leave_the_sign_in_unchecked() {
    let (mut fx, claude, id) = account();
    let home = fx.dir("never-asked");
    let before = stored(&mut fx, &id);
    for file in ["remote-settings.json", "settings.json"] {
        let path = home.join(file);
        let own = fs::read(&path).ok();
        for way in ["broken", "a folder"] {
            claude.stands(Introduced::Stays);
            if way == "broken" {
                fs::write(&path, "{\"hooks\": ").unwrap();
            } else {
                fs::remove_file(&path).unwrap();
                fs::create_dir(&path).unwrap();
            }
            let sign_in = check(&mut fx, &id);
            println!("{file}, {way}: {:?}, {sign_in}", claude.log());
            assert_eq!(claude.log(), [""; 0], "{file}, {way}: a client was started");
            assert_eq!(sign_in, before, "{file}, {way}");
            let named = in_the_way(&mut fx, &id);
            assert_eq!(named, names(&fx, &path, "unreadable"), "{file}, {way}");
        }
        fs::remove_dir(&path).unwrap();
        if let Some(own) = own {
            fs::write(&path, own).unwrap();
        }
    }
    claude.stands(Introduced::Stays);
    let after = check(&mut fx, &id);
    assert_eq!(after["state"], "signed_in");
    assert_ne!(after["checked_at"], before["checked_at"]);
    assert_eq!(in_the_way(&mut fx, &id), Value::Null);
    claude.stands(Introduced::Stays);
}
