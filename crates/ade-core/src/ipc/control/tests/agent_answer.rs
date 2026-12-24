//! An answer from the page to the question a tab waits with (core-ipc.md 4.5.16). What a request
//! of OpenCode asks is in `agents/opencode/question_tests.rs`.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use serde_json::{Value, json};

use super::{Client, Core, FEATURES, FakeContainment, ok};
use crate::{
    ipc::{Features, owner_principal, welcome_with},
    wire::common::{AuthScheme, Principal, PrincipalKind},
};

const FEATURE: &str = "agent_answer";
const COMMAND: &str = "cd build && touch marker";

/// A stand-in for the private server of an OpenCode tab. It takes one answer for each request.
struct Standin {
    url: String,
    cwd: PathBuf,
    open: Mutex<Vec<Value>>,
    taken: Mutex<Vec<(String, Value)>>,
    /// The next answer is dropped without a word.
    mute: AtomicBool,
    events: Mutex<Vec<TcpStream>>,
}

impl Standin {
    fn start(cwd: PathBuf, open: Vec<Value>) -> Arc<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let standin = Arc::new(Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            cwd,
            open: Mutex::new(open),
            taken: Mutex::default(),
            mute: AtomicBool::new(false),
            events: Mutex::default(),
        });
        let serves = Arc::clone(&standin);
        thread::spawn(move || {
            for stream in listener.incoming() {
                serves.serve(stream.unwrap());
            }
        });
        standin
    }

    fn serve(&self, stream: TcpStream) {
        let mut request = BufReader::new(stream);
        let mut line = String::new();
        if request.read_line(&mut line).unwrap_or_default() == 0 {
            return;
        }
        let target = line.split_ascii_whitespace().nth(1).unwrap();
        let route = target.split('?').next().unwrap().to_owned();
        let mut length = 0;
        while line != "\r\n" {
            line.clear();
            if request.read_line(&mut line).unwrap_or_default() == 0 {
                return;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        request.read_exact(&mut body).unwrap();
        let mut stream = request.into_inner();
        if route == "/api/event" {
            let ready = "data: {\"type\":\"server.connected\",\"data\":{}}\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{ready}\r\n",
                ready.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            self.events.lock().unwrap().push(stream);
            return;
        }
        let (status, data) = if let Some(id) = route
            .strip_prefix("/api/session/ses_fixture/permission/")
            .and_then(|rest| rest.strip_suffix("/reply"))
        {
            if self.mute.swap(false, Ordering::SeqCst) {
                return;
            }
            if self.settle(id) {
                let answer = serde_json::from_slice(&body).unwrap();
                self.taken.lock().unwrap().push((id.to_owned(), answer));
                ("204 No Content", Value::Null)
            } else {
                ("404 Not Found", Value::Null)
            }
        } else {
            let call = |id: &str, input: Value| json!({"type": "tool", "id": id, "state": {"status": "running", "input": input}});
            let data = match route.as_str() {
                "/api/session/ses_fixture" => {
                    json!({"id": "ses_fixture", "location": {"directory": self.cwd}, "time": {}})
                }
                "/api/session/active" => json!({"ses_fixture": {}}),
                "/api/session/ses_fixture/message" | "/api/form" => json!([]),
                "/api/session/ses_fixture/message/msg_complete" => json!({"content": [
                    call("call_shell", json!({"command": COMMAND})),
                    call("call_read", json!({"path": ".env"})),
                ]}),
                "/api/permission/request" => json!(*self.open.lock().unwrap()),
                _ => panic!("unexpected OpenCode request: {route}"),
            };
            ("200 OK", data)
        };
        let body = if data.is_null() {
            String::new()
        } else {
            json!({"data": data}).to_string()
        };
        // The core may have gone meanwhile.
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    /// Whether the request was still open.
    fn settle(&self, id: &str) -> bool {
        let mut open = self.open.lock().unwrap();
        let before = open.len();
        open.retain(|request| request["id"] != id);
        open.len() < before
    }
}

/// The question once it is the wanted one, by the id of its wait.
async fn until(window: &mut Client, terminal: &str, wanted: Option<&str>) -> Value {
    let args = json!({"terminal_id": terminal});
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let answer = window.req("agent.question", args.clone()).await;
            let question = ok(&answer)["question"].clone();
            if question["id"].as_str() == wanted {
                break question;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}

/// Event: an agent asks while its person is away, and two of their devices show the question. One
/// press answers what it was made for, and only once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_press_answers_the_shown_question_once() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut older = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut older).await;
    let (tab, _launch) = core
        .launch(&mut older, &project, &account, "worker", "worker")
        .await;
    let terminal = tab["terminal"]["id"].as_str().unwrap().to_owned();
    let refused = older
        .req("agent.question", json!({"terminal_id": terminal}))
        .await;
    assert_eq!(refused["error"]["code"], "unknown_op", "{refused}");

    let wanted = [FEATURES, &[FEATURE]].concat();
    let (mut window, _) = core.hello(core.owner_pid, None, &wanted).await;
    let (mut other, _) = core.hello(core.owner_pid, None, &wanted).await;
    until(&mut window, &terminal, None).await;

    let records: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/opencode/v2/pending.json"
    ))
    .unwrap();
    let requests = ["required", "read"].map(|name| records[name].clone());
    let [first, second] = [0, 1].map(|index| requests[index]["id"].as_str().unwrap().to_owned());
    let [shown, next] = [&first, &second].map(|id| format!("permission:1:{id}"));
    let cwd = core.root.path().canonicalize().unwrap();
    let standin = Standin::start(cwd.clone(), requests.to_vec());
    crate::pty::tests_hook::follow_server(&core.service().pty, &terminal, &standin.url, cwd);

    let question = until(&mut window, &terminal, Some(&shown)).await;
    assert_eq!(
        question,
        json!({
            "id": shown, "kind": "permission", "tool": "shell", "text": COMMAND, "cut": false,
            "others": 1, "choices": [{"id": "once"}, {"id": "reject"}],
        })
    );
    let press =
        |id: &str, choice: &str| json!({"terminal_id": terminal, "id": id, "choice": choice});
    // Neither is sent: a choice it does not have, and a question it does not show.
    let answer = window.req("agent.answer", press(&shown, "option_1")).await;
    assert_eq!(answer["error"]["code"], "invalid_argument", "{answer}");
    let answer = window.req("agent.answer", press(&next, "once")).await;
    let settled = |answer: &Value| {
        assert_eq!(answer["error"]["code"], "conflict", "{answer}");
        assert_eq!(answer["error"]["details"]["reason"], "question_answered");
    };
    settled(&answer);
    // Without a word from the server the question stays, and the same press can be made again.
    standin.mute.store(true, Ordering::SeqCst);
    let answer = window.req("agent.answer", press(&shown, "once")).await;
    assert_eq!(answer["error"]["code"], "timeout", "{answer}");
    assert_eq!(answer["error"]["details"]["what"], "answer");
    assert!(standin.taken.lock().unwrap().is_empty());

    let (one, two) = tokio::join!(
        window.req("agent.answer", press(&shown, "once")),
        other.req("agent.answer", press(&shown, "reject")),
    );
    let (taken, late, decision) = if one["ok"] == true {
        (one, two, "once")
    } else {
        (two, one, "reject")
    };
    assert_eq!(*ok(&taken), json!({}));
    settled(&late);
    let sent = vec![(first, json!({"decision": decision}))];
    assert_eq!(*standin.taken.lock().unwrap(), sent);

    // The tab waits with the next request, and tells so.
    let question = until(&mut other, &terminal, Some(&next)).await;
    assert_eq!(question["text"], ".env\n\n{\n  \"path\": \".env\"\n}");
    assert_eq!(question["others"], 0);
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let tabs = window
                .req("terminal.list", json!({"project_id": project}))
                .await;
            if ok(&tabs)["terminals"][0]["waits"]["id"] == next.as_str() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    // The person answers at the computer, and then presses a button that still stands.
    assert!(standin.settle(&second));
    settled(&window.req("agent.answer", press(&next, "once")).await);
    assert_eq!(*standin.taken.lock().unwrap(), sent);
    until(&mut window, &terminal, None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_is_the_persons_own() {
    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    let owner = owner_principal(AuthScheme::Peer);
    for (kind, expected) in [
        (PrincipalKind::Owner, true),
        (PrincipalKind::Phone, true),
        (PrincipalKind::Role, false),
        (PrincipalKind::Cli, false),
    ] {
        let principal = Principal {
            kind,
            ..owner.clone()
        };
        for (names, offered) in [
            (vec!["agents".to_owned(), FEATURE.to_owned()], expected),
            (vec!["agents".to_owned()], false),
            (vec![FEATURE.to_owned()], false),
        ] {
            let features = Features::requested(&names);
            let welcome = welcome_with(&core.service(), &principal, features);
            let has = welcome.features.contains(&FEATURE.to_owned());
            assert_eq!(has, offered, "{kind:?} {names:?}");
            if kind == PrincipalKind::Phone {
                let ops = &welcome.grants[0].ops;
                for op in ["agent.question", "agent.answer"] {
                    assert_eq!(ops.contains(&op.to_owned()), offered, "{names:?}");
                }
            }
        }
    }
}
