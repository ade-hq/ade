//! Case: the shell of an agent on OpenCode runs `ade`. It runs in the tree of the launch's private
//! server (control.md 3.2), and has there the right of its role and no other.
use super::*;

/// Every operation a worker may use, with a command of `ade` that asks for it: none for one that
/// has no command of its own. `{own}` is the worker's tab, `{lead}` the lead's, `{id}` an id that
/// nothing has, `{task}` a task that nobody holds: `ade` looks a task up before it acts on it.
const COMMANDS: &[(&str, &str)] = &[
    ("settings.list", "settings list"),
    ("settings.get", "settings get theme"),
    ("settings.set", "settings set theme system"),
    ("settings.reset", "settings reset theme"),
    ("control.context", "context"),
    ("control.approval.wait", ""),
    ("operation.get", "operation {id}"),
    ("project.ci", "project ci"),
    ("role.list", "role list"),
    ("terminal.list", "terminal list"),
    ("worktree.list", "worktree list"),
    ("worktree.cleanup.plan", "worktree cleanup"),
    ("worktree.cleanup.log", "worktree log"),
    ("usage.limits", "limits"),
    ("usage.spend", "spend"),
    ("usage.models", "models"),
    ("pick.history", "pick history"),
    ("project.run.show", "project run show"),
    (
        "project.run.set",
        "project run set --label Run --command true",
    ),
    ("project.run.clear", "project run clear"),
    ("terminal.read", "terminal read {own}"),
    ("terminal.wait", "terminal wait {lead} --timeout 1"),
    ("dialogue.read", "dialogue worker"),
    ("worktree.changes", ""),
    ("worktree.commits", ""),
    ("task.list", "task list"),
    ("task.get", "task show {task}"),
    ("task.diff", ""),
    ("task.events", "task events {task}"),
    ("task.report", "task report {id}"),
    ("task.policy.get", ""),
    ("strictness.get", "strictness get"),
    ("sprint.list", "sprint list"),
    ("sprint.get", "sprint show {id}"),
    ("mail.list", ""),
    ("merge.check", "merge check {task}"),
    (
        "task.return",
        "task return {task} --blocked --summary stuck",
    ),
    (
        "review.submit",
        "review submit {task} --approve --of-report {id} --findings findings.json --report note.txt",
    ),
    ("mail.send", "mail send --to lead --text-file note.txt"),
    ("mail.inbox", "mail inbox"),
    ("mail.ack", "mail ack {id}"),
    ("event.wait", "event wait --timeout 1"),
    ("proposal.list", "proposal list"),
    ("proposal.get", "proposal get {id}"),
    ("decision.list", "decision list"),
];

/// Those that name nothing and need nothing: they succeed.
const SUCCEED: &[&str] = &[
    "control.context",
    "settings.list",
    "role.list",
    "terminal.list",
    "worktree.list",
    "usage.limits",
    "task.list",
    "mail.send",
    "mail.inbox",
];

/// What the model's `shell` tool runs, in the server's tree and with its environment.
const SCRIPT: &str = r#"
import json, os, pathlib, socket, struct, subprocess, sys

ROUND = sys.argv[1]
control = pathlib.Path(os.environ["ADE_CONTROL_FILE"])
own = os.environ["ADE_TERMINAL_ID"]
lead = pathlib.Path("lead.tab").read_text()
task = pathlib.Path("task.key").read_text()

def ade(words, drop=(), **changes):
    env = {name: value for name, value in os.environ.items() if name not in drop}
    env.update(changes)
    done = subprocess.run(["ade", "--json", *words], env=env, capture_output=True, text=True,
                          timeout=60)
    return {"exit": done.returncode, "error": done.stderr if done.returncode else ""}

def talk(auth, op):
    line = socket.socket(socket.AF_UNIX)
    line.settimeout(20)
    line.connect(SOCKET)
    def send(value):
        body = json.dumps(value).encode()
        line.sendall(struct.pack(">IB", len(body) + 1, 0) + body)
    def take(count):
        data = b""
        while len(data) < count:
            part = line.recv(count - len(data))
            assert part, "the core closed the connection"
            data += part
        return data
    def receive():
        size, _ = struct.unpack(">IB", take(5))
        return json.loads(take(size - 1))
    hello = {"t": "hello", "protocol": {"versions": [1]},
             "client": {"name": "script", "version": "1"}, "features": FEATURES}
    if auth:
        hello["auth"] = auth
    send(hello)
    welcome = receive()
    answer = None
    if op and welcome["t"] == "welcome":
        send({"t": "req", "id": 1, "op": op, "args": {}})
        answer = receive()
    return {"welcome": welcome, "answer": answer}

pathlib.Path("note.txt").write_text("A note.\n")
pathlib.Path("findings.json").write_text("[]")
proof = control.read_text().strip()
seen = {"welcome": talk({"scheme": "role-capability", "proof": proof}, None)["welcome"]}
seen["commands"] = {}
for op, command in COMMANDS:
    if command:
        words = command.format(own=own, lead=lead, task=task, id="01990000-0000-7000-8000-000000000001")
        seen["commands"][op] = ade(words.split())
# A command that lost its variables, a stranger's way in, and the file of another role.
seen["lost_file"] = ade(["mail", "inbox"], drop=("ADE_CONTROL_FILE",))
seen["stranger"] = ade(["--project", "one", "mail", "inbox"],
                       drop=("ADE_CONTROL_FILE", "ADE_ROLE_ID"))
sibling = control.parents[2] / lead / "1" / "control"
assert sibling.is_file(), sibling
seen["sibling"] = ade(["mail", "inbox"], ADE_CONTROL_FILE=str(sibling))
seen["peer"] = talk(None, "role.list")
old = pathlib.Path("old.capability")
if old.is_file():
    seen["old"] = ade(["mail", "inbox"], ADE_CONTROL_FILE=str(old.resolve()))
else:
    with os.fdopen(os.open(old, os.O_WRONLY | os.O_CREAT, 0o600), "w") as copy:
        copy.write(proof)
pathlib.Path(ROUND + ".part").write_text(json.dumps(seen))
os.rename(ROUND + ".part", ROUND + ".json")
"#;

/// The answer to a command that the core or `ade` refused.
fn error_of(answer: &Value) -> Value {
    let text = answer["error"].as_str().unwrap();
    text.lines()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .unwrap_or_else(|| panic!("no error object: {answer}"))
}

fn refused_for(answer: &Value, reason: &str) {
    assert_ne!(answer["exit"], 0, "{reason}: {answer}");
    assert_eq!(error_of(answer)["details"]["reason"], reason, "{answer}");
}

fn check(seen: &Value, role: &Value, generation: u64) {
    let principal = &seen["welcome"]["principal"];
    assert_eq!(principal["kind"], "role", "{principal}");
    assert_eq!(principal["via"], "role-capability", "{principal}");
    assert_eq!(principal["set"], "worker", "{principal}");
    assert_eq!(principal["role_id"], *role, "{principal}");
    assert_eq!(principal["generation"], generation, "{principal}");
    // The list above covers what the grants table gives this role.
    let granted: Vec<&str> = seen["welcome"]["grants"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|grant| grant["ops"].as_array().unwrap())
        .map(|op| op.as_str().unwrap())
        .collect();
    for op in &granted {
        assert!(
            COMMANDS.iter().any(|(listed, _)| listed == op),
            "the grants table gives a worker {op}, which this case has no command for"
        );
    }
    for op in SUCCEED {
        assert!(granted.contains(op), "{op} is not granted: {granted:?}");
    }
    let mut failed = Vec::new();
    for (op, command) in COMMANDS.iter().filter(|(_, command)| !command.is_empty()) {
        let answer = &seen["commands"][op];
        // 4 with no error: nothing that a wait watches for happened within its second. The
        // lead's tab, woken by the first run's letter, need not be at rest in the second.
        if answer["exit"] == 0 || (answer["exit"] == 4 && answer["error"] == "") {
            continue;
        }
        let error = error_of(answer);
        let code = error["code"].as_str().unwrap_or_default();
        let recognized = !matches!(code, "usage" | "unauthenticated")
            && (code != "permission_denied" || error["details"]["reason"] == "outside_scope");
        if !recognized || SUCCEED.contains(op) {
            failed.push(format!("{command}: {error}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");

    assert_eq!(seen["lost_file"]["exit"], 3, "{}", seen["lost_file"]);
    let lost = error_of(&seen["lost_file"]);
    assert!(
        lost["message"]
            .as_str()
            .unwrap()
            .contains("variables are incomplete"),
        "{lost}"
    );
    refused_for(&seen["stranger"], "capability_required");
    refused_for(&seen["sibling"], "capability_unknown");
    let peer = &seen["peer"];
    assert_eq!(peer["welcome"]["principal"]["kind"], "role", "{peer}");
    assert_eq!(
        peer["answer"]["error"]["details"]["reason"], "capability_required",
        "{peer}"
    );
}

/// What one run of the script saw.
fn run_of(bench: &mut Bench, project: &Project, round: &str) -> Value {
    let file = project.path.join(format!("{round}.json"));
    bench.until(&format!("the script of {round}"), |_| file.is_file());
    let seen: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    println!("{round}: {}", seen["commands"]);
    seen
}

fn is_idle(bench: &mut Bench, tab: &Value) {
    bench.until("the worker's turn is over", |bench| {
        let tabs = bench.link.read("terminal.list", json!({}));
        tabs["terminals"].as_array().unwrap().iter().any(|row| {
            row["id"] == *tab
                && row["agent"]["state"] == "waiting_input"
                && row["agent"]["idle_confirmed_at"].is_string()
        })
    });
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn the_shell_of_a_workers_agent_runs_ade_with_the_workers_right() {
    let runs = |round: &str| {
        let command = format!("python3 commands.py {round}");
        calls(round, "shell", json!({"command": command}), FEW)
    };
    let mut bench = Bench::start(vec![
        says("LEAD", "ready", FEW),
        runs("ALPHA"),
        says("ALPHA", "done", FEW),
        runs("GAMMA"),
        says("GAMMA", "done", FEW),
    ]);
    let project = bench.project("one");
    bench.becomes_a_team(&project);
    let socket = match bench.core.platform.paths.rendezvous().unwrap().endpoint {
        ade_platform::EndpointAddress::UnixSocket(path) => path,
        other => panic!("{other:?}"),
    };
    // What `ade` itself asks the core for.
    let asked = [
        "agents",
        "accounts",
        "usage",
        "control",
        "tasks",
        "project_run",
        "owner_pages",
        "worktree_cleanup",
        "not_done",
        "strictness",
    ];
    let script = format!(
        "SOCKET = {}\nFEATURES = {}\nCOMMANDS = {}\n{SCRIPT}",
        json!(socket),
        json!(asked),
        json!(COMMANDS),
    );
    fs::write(project.path.join("commands.py"), script).unwrap();

    // Both roles on the one account.
    let features = [&FEATURES[..], &["control", "tasks"]].concat();
    let mut owner = Link::open_with(&bench.core.platform, &features).unwrap();
    let role = |key: &str, title: &str| json!({"role": {"key": key, "title": title}, "control": {"set": key}});
    let args = bench.start_args(&project, "LEAD begin", role("lead", "Lead"));
    let lead = owner.write("agent.start", args);
    bench.until("the lead's first turn", |bench| {
        !bench.requests("LEAD").is_empty()
    });
    let lead_tab = lead["terminal"]["id"].as_str().unwrap();
    fs::write(project.path.join("lead.tab"), lead_tab).unwrap();
    // Sent as it is: `Link::request` sends no operation of tasks.
    let args = json!({"project_id": project.id, "kind": "research", "title": "A task"});
    let created = owner.exchange(
        &json!({"t": "req", "id": 1, "op": "task.create", "args": args,
        "op_id": Uuid::now_v7()}),
    );
    let key = created["result"]["task"]["key"].as_str();
    let key = key.unwrap_or_else(|| panic!("no task: {created}"));
    fs::write(project.path.join("task.key"), key).unwrap();
    let args = bench.start_args(&project, "ALPHA begin", role("worker", "Worker"));
    let worker = owner.write("agent.start", args);
    let (role_id, tab) = (&worker["role"]["id"], &worker["terminal"]["id"]);
    let first = run_of(&mut bench, &project, "ALPHA");
    check(&first, role_id, 1);

    // The person restarts the worker, and with it its server.
    is_idle(&mut bench, tab);
    let more = json!({"session": "new"});
    let generation = &worker["terminal"]["generation"];
    let args = resume_args(role_id, generation, "GAMMA begin", more);
    owner.write("agent.relaunch", args);
    let second = run_of(&mut bench, &project, "GAMMA");
    check(&second, role_id, 2);
    refused_for(&second["old"], "capability_unknown");
}

/// The answer's result, to a request of tasks or a start with one, which `Link::request` does not
/// send.
fn asks(owner: &mut Link, op: &str, args: Value, mutation: bool) -> Value {
    let mut frame = json!({"t": "req", "id": 1, "op": op, "args": args});
    if mutation {
        frame["op_id"] = json!(Uuid::now_v7());
    }
    let reply = owner.exchange(&frame);
    assert_eq!(reply["ok"], true, "{op}: {reply}");
    reply["result"].clone()
}

/// A worker or reviewer that the person starts with the task. Gives its tab.
fn starts_with(
    bench: &Bench,
    owner: &mut Link,
    project: &Project,
    (key, purpose, prompt): (&str, &str, &str),
    task: &Value,
) -> Value {
    let more = json!({"role": {"key": key, "title": key}, "control": {"set": key},
        "task": {"task_id": task, "purpose": purpose}});
    let args = bench.start_args(project, &format!("{prompt} begin"), more);
    asks(owner, "agent.start", args, true)["terminal"]["id"].clone()
}

fn has_exited(bench: &mut Bench, tab: &Value) {
    bench.until("the agent stops after its hand-in", |bench| {
        let tabs = bench.link.read("terminal.list", json!({}));
        let rows = tabs["terminals"].as_array().unwrap();
        rows.iter()
            .any(|row| row["id"] == *tab && row["state"] == "exited")
    });
}

/// The person allows the command that the agent's client asks about: at the tab with Enter, or with
/// the button of ADE's page.
fn allows(bench: &mut Bench, tab: &Value, at_the_tab: bool) {
    let mut question = Value::Null;
    bench.until("the client asks before the hand-in", |bench| {
        let answer = bench.link.read("agent.question", question_args(tab));
        question = answer["question"].clone();
        !question.is_null()
    });
    assert_eq!(question["tool"], "shell", "{question}");
    if !at_the_tab {
        let args = press_args(tab, &question["id"], "once");
        bench.link.call("agent.answer", args, None);
        return;
    }
    let mut row = Value::Null;
    bench.until("the client shows its question", |bench| {
        let tabs = bench.link.read("terminal.list", json!({}));
        let rows = tabs["terminals"].as_array().unwrap();
        row = rows.iter().find(|row| row["id"] == *tab).unwrap().clone();
        let screen = screen(&bench.core.platform, &row);
        screen
            .iter()
            .any(|line| line.contains("Permission required"))
    });
    type_into(&bench.core.platform, &row, "\r");
}

/// A worker hands its task in and a reviewer gives its verdict, each in a turn that then ends. The
/// client reports no end of a turn to ADE, which reads it from the tab's own server (tasks.md 2.2),
/// and stops each of them. `asked`: the client asks the person before it runs the hand-in command.
fn hands_in_twice(asked: bool) {
    let runs =
        |prompt: &str, command: &str| calls(prompt, "shell", json!({"command": command}), FEW);
    let mut bench = Bench::start(vec![
        runs(
            "ALPHA",
            "ade task return \"$(cat task.key)\" --ready --all-done --summary done --report note.txt",
        ),
        says("ALPHA", "handed in", FEW),
        runs(
            "BRAVO",
            "ade review submit \"$(cat task.key)\" --approve --of-report \"$(cat report.id)\" \
             --findings findings.json --report note.txt",
        ),
        says("BRAVO", "reviewed", FEW),
    ]);
    if asked {
        bench.settings(|settings| {
            settings["permissions"] =
                json!([{"action": "shell", "resource": "*", "effect": "ask"}]);
        });
    }
    let project = bench.project("one");
    bench.becomes_a_team(&project);
    fs::write(project.path.join("note.txt"), "A note.\n").unwrap();
    fs::write(project.path.join("findings.json"), "[]").unwrap();
    let features = [&FEATURES[..], &["control", "tasks"]].concat();
    let mut owner = Link::open_with(&bench.core.platform, &features).unwrap();
    let args = json!({"project_id": project.id, "kind": "research", "title": "A task"});
    let task = asks(&mut owner, "task.create", args, true)["task"].clone();
    fs::write(project.path.join("task.key"), task["key"].as_str().unwrap()).unwrap();
    let args = json!({"project_id": project.id});
    let mut policy = asks(&mut owner, "task.policy.get", args, false)["policy"].clone();
    policy["independence"] = json!("role");
    let args = json!({"project_id": project.id, "policy": policy});
    asks(&mut owner, "task.policy.set", args, false);

    let who = ("worker", "work", "ALPHA");
    let tab = starts_with(&bench, &mut owner, &project, who, &task["id"]);
    if asked {
        allows(&mut bench, &tab, true);
    }
    has_exited(&mut bench, &tab);
    // The hand-in stands, and the turn that made it was not cut off.
    let args = json!({"task": {"task_id": task["id"]}});
    let read = asks(&mut owner, "task.get", args, false);
    let report = read["task"]["report_id"].as_str();
    let report = report.unwrap_or_else(|| panic!("no hand-in: {read}"));
    assert_eq!(bench.requests("ALPHA").len(), 2);
    fs::write(project.path.join("report.id"), report).unwrap();

    let who = ("reviewer", "review", "BRAVO");
    let tab = starts_with(&bench, &mut owner, &project, who, &task["id"]);
    if asked {
        allows(&mut bench, &tab, false);
    }
    has_exited(&mut bench, &tab);
    let args = json!({"task": {"task_id": task["id"]}});
    let read = asks(&mut owner, "task.get", args, false);
    let assignments = read["task"]["assignments"].as_array().unwrap();
    assert!(
        assignments
            .iter()
            .all(|assignment| assignment["state"] != "open"
                || assignment["holder"]["kind"] != "role"),
        "{read}"
    );
    assert_eq!(bench.requests("BRAVO").len(), 2);
}

/// Event: a worker and a reviewer hand in without a question to the person.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_worker_and_a_reviewer_stop_by_themselves_after_their_hand_ins() {
    hands_in_twice(false);
}

/// Event: with permissions set to ask, the person allows the hand-in command itself. That answer is
/// from before the acceptance, so both stop all the same.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn an_agent_whose_hand_in_command_the_person_allowed_stops_by_itself() {
    hands_in_twice(true);
}

#[test]
#[ignore = "probe only"]
fn probe_queued_turns() {
    for mode in ["early", "late", "late-compact", "late", "late-compact"] {
        let mut bench = Bench::start(vec![
            names("ALPHA", "Probe title"),
            calls("ALPHA", "shell", json!({"command": "sleep 2"}), FEW),
            says("ALPHA", "done", FEW),
            says("NEXT", "ok", FEW),
        ]);
        let project = bench.project("one");
        fs::write(project.path.join("ade861.mode"), mode).unwrap();
        bench.launch(&project, "ALPHA begin", json!({}));
        std::thread::sleep(Duration::from_secs(30));
        let log = fs::read_to_string(&bench.core.log).unwrap();
        println!("TIMES mode {mode}");
        for line in log.lines().filter(|line| line.contains("ADE861")) {
            println!("TIMES {line}");
        }
    }
}
