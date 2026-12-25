//! The tab follows the session that its client shows. The events and the server's answers have the
//! fields of 2.4.1 and 2.5.1, with made-up ids and times.

use ade_platform::{
    Environment, InstanceGuard, Platform,
    fake::{self, FakeConfig},
};
use rusqlite::Connection;
use serde_json::json;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::Notify,
};

use super::*;
use crate::{
    claude::{LaunchAccount, LaunchRequest},
    wire::{
        accounts::{AccountKind, ResolvedBy},
        agents::AccountClient,
    },
};

const TERMINAL: &str = "terminal-1";
const FIRST: &str = "ses_first";
const SECOND: &str = "ses_second";
const CHILD: &str = "ses_child";
/// The client's title for the first session, whose name is longer than the 40 it shows.
const FIRST_TITLE: &str = "OC | Rename the settings page and move its…";

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../tests/fixtures/opencode/v2/sessions.json"
    ))
    .unwrap()
}

/// `None`: the server fails.
fn answer(server: &Value, request: &str) -> Option<Value> {
    let url = reqwest::Url::parse(&format!("http://opencode{request}")).unwrap();
    let route: Vec<_> = url.path().trim_start_matches("/api/").split('/').collect();
    let data = match route[..] {
        ["session"] => {
            let query: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
            for (name, value) in [
                ("parentID", "null"),
                ("archived", "false"),
                ("order", "desc"),
            ] {
                assert_eq!(query[name], value);
            }
            let text = query.get("search").cloned().unwrap_or_default();
            let sessions = server["sessions"].as_object().unwrap().values();
            let mut found: Vec<_> = sessions
                .filter(|session| {
                    session["parentID"].is_null()
                        && session["location"]["directory"] == query["directory"]
                        && session["title"].as_str().unwrap().contains(&text)
                })
                .cloned()
                .collect();
            found.sort_by_key(|session| -session["time"]["updated"].as_i64().unwrap());
            found.truncate(query["limit"].parse().unwrap());
            Value::Array(found)
        }
        ["session", "active"] => server["active"].clone(),
        ["permission", "request"] => json!([]),
        ["form"] => server["forms"].clone(),
        ["session", id] if server["unreadable"] == id => return None,
        ["session", id] => server["sessions"][id].clone(),
        ["session", id, "message"] => server["messages"][id].clone(),
        _ => panic!("unexpected OpenCode request: {request}"),
    };
    Some(json!({"data": data}))
}

/// The server is asked for a title, and may answer.
#[derive(Default)]
struct Named {
    asked: Notify,
    answers: Notify,
}

async fn serve(listener: TcpListener, server: Arc<Mutex<Value>>, named: Arc<Named>) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        assert!(stream.read_line(&mut line).await.unwrap() > 0);
        let request = line.split_ascii_whitespace().nth(1).unwrap().to_owned();
        while line != "\r\n" {
            line.clear();
            assert!(stream.read_line(&mut line).await.unwrap() > 0);
        }
        let holds = server.lock().unwrap()["holds_names"] == true;
        if holds && request.starts_with("/api/session?") {
            named.asked.notify_one();
            named.answers.notified().await;
        }
        let (status, body) = match answer(&server.lock().unwrap(), &request) {
            Some(body) => ("200 OK", body.to_string()),
            None => ("500 Internal Server Error", "{}".into()),
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let stream = stream.get_mut();
        stream.write_all(response.as_bytes()).await.unwrap();
    }
}

/// A role whose tab was launched on the first session.
struct Tab {
    server: Arc<Mutex<Value>>,
    named: Arc<Named>,
    endpoint: Endpoint,
    snapshot: Arc<Mutex<Snapshot>>,
    monitor: Mutex<Option<Monitor>>,
    looks: tokio::sync::mpsc::UnboundedReceiver<mpsc::SyncSender<()>>,
    role: Generation,
    store: Store,
    database: Connection,
    _guard: InstanceGuard,
    _platform: Platform,
    _dir: tempfile::TempDir,
}

impl Tab {
    async fn open() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("opencode")).unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(&root)).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        // Rows the real flow reaches through projects and launches.
        let database = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
        database
            .execute_batch("PRAGMA foreign_keys = OFF;")
            .unwrap();
        role(&database, 1, "{}");
        let account = LaunchAccount {
            account_id: "account-1".into(),
            resolved_by: ResolvedBy::Explicit,
            kind: AccountKind::Subscription,
            program: root.join(AccountClient::OpenCode2.program()),
            home: Some(root.join("opencode")),
            client_version: Some("2.5.1".into()),
        };
        let mut env = Environment::new();
        env.set("HOME", &root);
        let request = LaunchRequest {
            terminal_id: TERMINAL,
            role_id: "role-1",
            generation: 1,
            cwd: &root,
            owner_home: &root,
            account: &account,
            resume: None,
            model: None,
            effort: None,
            prompt: None,
            title: "Agent",
            forwarder: &root.join("ade-core"),
            generation_dir: &root.join("generation"),
        };
        let client = AccountClient::OpenCode2.definition();
        let plan = client.adapter.launch(request, env, 0).unwrap();
        store.put_claude_plan(TERMINAL, &plan).unwrap();
        let role = store.claude_generation(TERMINAL, 1).unwrap().unwrap();

        let mut server = fixture();
        for session in server["sessions"].as_object_mut().unwrap().values_mut() {
            session["location"] = json!({"directory": root});
        }
        server["active"] = json!({});
        server["forms"] = json!([]);
        let server = Arc::new(Mutex::new(server));
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let named = Arc::new(Named::default());
        tokio::spawn(serve(listener, server.clone(), named.clone()));
        let endpoint = Endpoint::fixture(&url, root);
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        let (drain, looks) = tokio::sync::mpsc::unbounded_channel();
        let (first, _) = tokio::sync::mpsc::unbounded_channel();
        let monitor = Monitor {
            session: FIRST.into(),
            snapshot: snapshot.clone(),
            stop: None,
            drain,
            first,
            answers: tokio::sync::mpsc::unbounded_channel().0,
            endpoint: endpoint.clone(),
        };
        let mut tab = Self {
            server,
            named,
            endpoint,
            snapshot,
            monitor: Mutex::new(Some(monitor)),
            looks,
            role,
            store,
            database,
            _guard: guard,
            _platform: platform,
            _dir: dir,
        };
        tab.look().await;
        assert_eq!(tab.shown(), (FIRST, "standin/chosen"));
        tab
    }

    fn serves(&self, name: &str, data: Value) {
        self.server.lock().unwrap()[name] = data;
    }

    /// Whether the last of these events asks for a look at once.
    fn hears(&self, names: &[&str]) -> bool {
        let events = &fixture()["events"];
        let mut look = false;
        for name in names {
            assert!(events[*name].is_object(), "{name}");
            look = receive_event(&self.endpoint, FIRST, &self.snapshot, 1000, &events[*name]);
        }
        look
    }

    /// A look at the server and what the core takes from it, until nothing asks for another one.
    async fn look(&mut self) {
        loop {
            let look = reconcile(&self.endpoint, FIRST, &self.snapshot, 1000);
            tokio::time::timeout(CONNECT_BOUND, look).await.unwrap();
            let monitor = self.monitor.lock().unwrap();
            let monitor = monitor.as_ref().unwrap();
            monitor
                .record(&mut self.store, TERMINAL, 1, &mut self.role)
                .unwrap();
            self.store.save_claude(TERMINAL, &self.role).unwrap();
            if self.looks.try_recv().is_err() {
                break;
            }
        }
    }

    /// The person begins the second session in the client, and it works.
    async fn begin_second(&mut self) {
        self.serves("active", json!({SECOND: {"type": "running"}}));
        assert!(self.hears(&["second_created"]));
        self.hears(&["second_asked", "second_started"]);
        self.look().await;
        assert_eq!(self.shown(), (SECOND, "standin/other"));
    }

    /// The folder has a hundred more sessions, all newer than the others.
    fn has_newer(&self, name: impl Fn(usize) -> String) {
        let mut server = self.server.lock().unwrap();
        for n in 0..100 {
            let id = format!("ses_newer{n}");
            let mut session = server["sessions"][FIRST].clone();
            session["id"] = json!(id);
            session["title"] = json!(name(n));
            session["time"]["updated"] = json!(9000 + n);
            server["sessions"][&id] = session;
        }
    }

    fn shown(&self) -> (&str, &str) {
        (
            self.role.binding.session.id.as_deref().unwrap(),
            &self.role.session_model.as_ref().unwrap().name,
        )
    }

    fn counted(&self) -> Vec<(String, String)> {
        let mut records = self
            .database
            .prepare("SELECT session_id, record_id FROM usage_records ORDER BY 1, 2")
            .unwrap();
        let records = records
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        records.map(Result::unwrap).collect()
    }
}

fn role(database: &Connection, n: u8, launch: &str) {
    database
        .execute_batch(&format!(
            "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
               VALUES ('role-{n}', 'project-1', 'worker-{n}', 'Worker', 'open_code2',
                 'never_started', 0, 0);
             INSERT INTO terminals (id, project_id, cwd, cwd_canonical, shell_program, shell_args,
               env_names, cols, rows, state, generation, position, created_at, updated_at, role_id)
               VALUES ('terminal-{n}', 'project-1', '/', '/', 'sh', '[]', '[]', 80, 24, 'running', 1,
                 {n}, 0, 0, 'role-{n}');
             INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
               core_instance, started_at, launch)
               VALUES ('terminal-{n}', 1, 'running', 'boot', 'cgroup', '/', 'core', 0, '{launch}');"
        ))
        .unwrap();
}

fn pairs(records: &[(&str, &str)]) -> Vec<(String, String)> {
    let record = |(session, id): &(&str, &str)| (format!("account-1:{session}"), (*id).to_owned());
    records.iter().map(record).collect()
}

#[tokio::test]
async fn the_tab_goes_to_the_session_the_person_begins_in_the_client() {
    let mut tab = Tab::open().await;
    assert_eq!(tab.role.binding.state, AdapterState::WaitingInput);
    assert_eq!(tab.counted(), pairs(&[(FIRST, "msg_first")]));
    // The first session works on while the person begins another one.
    tab.hears(&["first_started"]);
    tab.begin_second().await;

    assert_eq!(tab.role.binding.state, AdapterState::Running);
    let variant = &tab.role.session_model.as_ref().unwrap().variant;
    assert_eq!(variant.as_deref(), Some("deep"));
    // The next launch goes on here.
    let session = tab.store.role("role-1").unwrap().unwrap().session.unwrap();
    assert_eq!(session.id.as_deref(), Some(SECOND));
    assert_eq!(session.bound_by, Some(AdapterBoundBy::Transition));
    assert!(session.resumable);
    // No other role gets one of the two while this one runs.
    for id in [FIRST, SECOND] {
        let client = AccountClient::OpenCode2;
        let holder = tab.store.claude_lease(id, "role-2", client).unwrap();
        assert_eq!(holder.unwrap().terminal, TERMINAL, "{id}");
    }

    // The answer that the first session finishes counts too, under that session.
    let late = fixture()["late"].clone();
    tab.server.lock().unwrap()["messages"][FIRST]
        .as_array_mut()
        .unwrap()
        .push(late);
    tab.hears(&["first_ended"]);
    tab.look().await;
    assert_eq!(tab.shown().0, SECOND);
    assert_eq!(
        tab.counted(),
        pairs(&[
            (FIRST, "msg_first"),
            (FIRST, "msg_late"),
            (SECOND, "msg_second")
        ])
    );
    assert!(!tab.role.usage_incomplete);
}

#[tokio::test]
async fn a_session_that_is_not_the_clients_own_leaves_the_tab_where_it_is() {
    let mut tab = Tab::open().await;
    assert!(!tab.hears(&["child_created"]));
    // A subagent gets its task the way a person writes.
    tab.hears(&["child_asked"]);
    tab.look().await;
    assert_eq!(tab.shown().0, FIRST);

    let elsewhere = tempfile::tempdir().unwrap();
    for (field, value) in [
        ("parentID", json!(FIRST)),
        ("time", json!({"created": 3000, "archived": 3000})),
        ("location", json!({"directory": elsewhere.path()})),
    ] {
        let had = tab.server.lock().unwrap()["sessions"][SECOND].clone();
        tab.server.lock().unwrap()["sessions"][SECOND][field] = value;
        tab.hears(&["second_created", "second_asked"]);
        tab.look().await;
        assert_eq!(tab.shown().0, FIRST, "{field}");
        assert!(tab.snapshot.lock().unwrap().left.is_empty(), "{field}");
        tab.server.lock().unwrap()["sessions"][SECOND] = had;
    }
    tab.begin_second().await;
}

/// Event: OpenCode fails when the tab asks about the session the person has begun.
#[tokio::test]
async fn a_session_that_could_not_be_read_is_asked_for_again() {
    for goes_back in [false, true] {
        let mut tab = Tab::open().await;
        tab.serves("active", json!({SECOND: {"type": "running"}}));
        tab.serves("unreadable", json!(SECOND));
        tab.hears(&["second_created", "second_asked", "second_started"]);
        tab.look().await;
        assert_eq!(tab.shown().0, FIRST);
        assert_eq!(tab.role.binding.state, AdapterState::Running);
        if goes_back {
            tab.hears(&["first_viewed"]);
            tab.look().await;
        }

        // OpenCode does not tell of the new session again.
        tab.serves("unreadable", Value::Null);
        tab.look().await;
        assert_eq!(tab.shown().0, if goes_back { FIRST } else { SECOND });
    }
}

#[tokio::test]
async fn the_tab_comes_back_with_the_person() {
    let mut tab = Tab::open().await;
    tab.begin_second().await;
    // An answer not seen before is seen.
    tab.hears(&["first_viewed"]);
    tab.look().await;
    assert_eq!(tab.shown(), (FIRST, "standin/chosen"));
    tab.hears(&["second_viewed"]);
    tab.look().await;
    assert_eq!(tab.shown().0, SECOND);

    // One that was seen leaves no event, only the terminal's title.
    titled(&tab.monitor, Some(FIRST_TITLE));
    tab.look().await;
    assert_eq!(tab.shown(), (FIRST, "standin/chosen"));
    let session = tab.store.role("role-1").unwrap().unwrap().session.unwrap();
    assert_eq!(session.id.as_deref(), Some(FIRST));

    // Two sessions with that name say nothing, and neither does the client's start screen.
    tab.hears(&["second_viewed"]);
    tab.look().await;
    let name = fixture()["sessions"][FIRST]["title"].clone();
    tab.server.lock().unwrap()["sessions"][SECOND]["title"] = name;
    for title in ["OpenCode", FIRST_TITLE] {
        titled(&tab.monitor, Some(title));
        tab.look().await;
        assert_eq!(tab.shown().0, SECOND, "{title}");
    }
}

/// Event: a hundred sessions of the folder are newer than the one the person goes back to.
#[tokio::test]
async fn a_title_finds_its_session_behind_a_hundred_newer_ones() {
    let mut tab = Tab::open().await;
    tab.begin_second().await;
    tab.has_newer(|n| format!("Something else {n}"));
    titled(&tab.monitor, Some(FIRST_TITLE));
    tab.look().await;
    assert_eq!(tab.shown().0, FIRST);
}

/// Event: a newer session has the name of the old one that the person goes back to.
#[tokio::test]
async fn a_title_that_two_sessions_can_have_leaves_the_tab_where_it_is() {
    let fixture = fixture();
    let name = fixture["sessions"][FIRST]["title"].as_str().unwrap();
    // The other names do not have the text of the title in them, and then they do: OpenCode gives
    // no more than a hundred, and the old session is not among those.
    for others in ["Something else", "Rename the settings page and move its"] {
        let mut tab = Tab::open().await;
        tab.begin_second().await;
        tab.has_newer(|n| match n {
            99 => name.into(),
            _ => format!("{others} {n}"),
        });
        titled(&tab.monitor, Some(FIRST_TITLE));
        tab.look().await;
        assert_eq!(tab.shown().0, SECOND, "{others}");
    }
}

/// Event: the person goes on to another session before OpenCode has said which one has the title.
#[tokio::test]
async fn a_title_the_person_has_left_brings_no_session_back() {
    let mut tab = Tab::open().await;
    titled(&tab.monitor, Some(FIRST_TITLE));
    tab.hears(&["second_created", "second_asked"]);
    tab.serves("holds_names", json!(true));
    let look = async {
        let look = reconcile(&tab.endpoint, FIRST, &tab.snapshot, 1000);
        tokio::time::timeout(CONNECT_BOUND, look).await.unwrap();
    };
    let goes_on = async {
        tab.named.asked.notified().await;
        titled(&tab.monitor, Some("OpenCode"));
        tab.named.answers.notify_one();
    };
    tokio::join!(look, goes_on);
    tab.serves("holds_names", json!(false));
    tab.look().await;
    assert_eq!(tab.shown().0, SECOND);
}

/// The tab waits as soon as one of its sessions does. The end of a turn waits only for the answer
/// to a question of its own session, one of its subagents included.
#[tokio::test]
async fn the_end_of_a_turn_does_not_wait_for_an_answer_in_another_session() {
    let mut question: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/opencode/v2/pending.json"
    ))
    .unwrap();
    let mut question = question["question"].take();
    for (asker, ended, at, waits) in [
        (SECOND, "first_ended", 4000, false),
        (CHILD, "first_ended", 4000, false),
        (FIRST, "first_ended", 4000, true),
        (FIRST, "second_ended", 5000, false),
        (SECOND, "second_ended", 5000, true),
        (CHILD, "second_ended", 5000, true),
    ] {
        let mut tab = Tab::open().await;
        tab.hears(&["first_started"]);
        tab.begin_second().await;
        let works = if ended == "first_ended" {
            SECOND
        } else {
            FIRST
        };
        tab.serves("active", json!({works: {"type": "running"}}));
        question["sessionID"] = json!(asker);
        tab.serves("forms", json!([question]));
        assert!(tab.hears(&[ended]));
        tab.look().await;
        assert_eq!(tab.role.binding.state, AdapterState::WaitingApproval);
        assert_eq!(tab.role.binding.idle_confirmed_at, None);
        let stopped = (!waits).then_some(at);
        assert_eq!(tab.role.last_stop, stopped, "{asker}, {ended}");

        tab.serves("active", json!({}));
        tab.serves("forms", json!([]));
        tab.look().await;
        assert_eq!(tab.role.binding.state, AdapterState::WaitingInput);
        assert_eq!(tab.role.last_stop, Some(at), "{asker}, {ended}");
    }
}

/// Event: a subagent of the session the person left has a question open, and OpenCode fails when
/// the tab asks whose subagent it is.
#[tokio::test]
async fn no_turn_ends_while_the_session_of_a_question_is_not_known() {
    let mut question: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/opencode/v2/pending.json"
    ))
    .unwrap();
    let mut question = question["question"].take();
    question["sessionID"] = json!(CHILD);
    let mut tab = Tab::open().await;
    tab.hears(&["first_started"]);
    tab.begin_second().await;
    tab.server.lock().unwrap()["sessions"][CHILD]["parentID"] = json!(FIRST);
    tab.serves("forms", json!([question]));
    tab.serves("unreadable", json!(CHILD));
    tab.hears(&["first_ended"]);
    tab.look().await;
    assert_eq!(tab.role.binding.state, AdapterState::WaitingApproval);
    assert_eq!(tab.role.last_stop, None);

    // It is known now, and the turn waits for the answer.
    tab.serves("unreadable", Value::Null);
    tab.look().await;
    assert_eq!(tab.role.last_stop, None);
    tab.serves("forms", json!([]));
    tab.look().await;
    assert_eq!(tab.role.last_stop, Some(4000));
}

/// While one session of the tab works, the role does, whichever of them the client shows.
#[tokio::test]
async fn the_role_is_idle_once_the_last_of_its_sessions_is() {
    let mut tab = Tab::open().await;
    tab.hears(&["first_started"]);
    tab.begin_second().await;
    tab.serves("active", json!({FIRST: {"type": "running"}}));
    tab.hears(&["second_ended"]);
    tab.look().await;
    assert_eq!(tab.role.binding.state, AdapterState::Running);
    assert_eq!(tab.role.last_stop, Some(5000));
    assert!(tab.role.turn.end.is_none());
    tab.serves("active", json!({}));
    let mut last = fixture()["events"]["first_ended"].take();
    last["created"] = json!(8000);
    receive_event(&tab.endpoint, FIRST, &tab.snapshot, 1000, &last);
    tab.look().await;
    assert_eq!(tab.role.binding.state, AdapterState::WaitingInput);
    let end = tab.role.turn.end.as_ref().unwrap();
    assert_eq!((end.at, end.outcome), (8000, TurnOutcome::Done));
}

/// The client lists the sessions of every role in the folder.
#[tokio::test]
async fn a_session_of_another_role_stays_with_that_role() {
    let mut tab = Tab::open().await;
    let launch = json!({"client": "open_code2", "session_id": SECOND}).to_string();
    role(&tab.database, 2, &launch);
    tab.hears(&["second_viewed"]);
    tab.look().await;
    assert_eq!(tab.shown().0, FIRST);
    assert_eq!(tab.counted(), pairs(&[(FIRST, "msg_first")]));

    tab.database
        .execute(
            "UPDATE generations SET state = 'ended', ended_at = 8000 WHERE terminal_id = ?1",
            ["terminal-2"],
        )
        .unwrap();
    tab.hears(&["second_viewed"]);
    tab.look().await;
    assert_eq!(tab.shown().0, SECOND);
}
