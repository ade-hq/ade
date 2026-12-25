//! Probe: what `ade` in the shell of a worker's agent is to the core.
use super::*;

const SCRIPT: &str = r#"
echo "command_v=$(command -v ade)"
echo "shell_env_control_file=$(env | grep -c '^ADE_CONTROL_FILE=')"
echo "shell_env_role_id=$(env | grep -c '^ADE_ROLE_ID=')"
echo "parent=$(tr '\0' ' ' < /proc/$PPID/cmdline)"
echo "parent_env_control_file=$(tr '\0' '\n' < /proc/$PPID/environ | grep -c '^ADE_CONTROL_FILE=')"
echo "shell_cgroup=$(cat /proc/self/cgroup)"
ade --json mail inbox
echo "inbox_exit=$?"
ade --json --project one mail inbox
echo "with_project_exit=$?"
python3 peer.py
echo "peer_exit=$?"
"#;

const PEER: &str = r#"
import json, socket, struct
line = socket.socket(socket.AF_UNIX)
line.settimeout(20)
line.connect(SOCKET)
def send(value):
    body = json.dumps(value).encode()
    line.sendall(struct.pack(">IB", len(body) + 1, 0) + body)
def take(count):
    data = b""
    while len(data) < count:
        data += line.recv(count - len(data))
    return data
def receive():
    size, _ = struct.unpack(">IB", take(5))
    return json.loads(take(size - 1))
send({"t": "hello", "protocol": {"versions": [1]}, "client": {"name": "peer", "version": "1"},
      "features": ["agents", "accounts", "control", "tasks"]})
welcome = receive()
print("peer_welcome", welcome["t"], json.dumps(welcome.get("principal")))
send({"t": "req", "id": 1, "op": "project.list", "args": {}})
answer = receive()
print("peer_project_list", answer.get("ok"), json.dumps(answer.get("error")))
"#;

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn probe_the_shell_of_a_workers_agent() {
    let mut bench = Bench::start(vec![
        calls(
            "ALPHA",
            "shell",
            json!({"command": "sh probe.sh > probe.txt 2>&1"}),
            FEW,
        ),
        says("ALPHA", "done", FEW),
    ]);
    let project = bench.project("one");
    bench.becomes_a_team(&project);
    let socket = match bench.core.platform.paths.rendezvous().unwrap().endpoint {
        ade_platform::EndpointAddress::UnixSocket(path) => path,
        other => panic!("{other:?}"),
    };
    fs::write(project.path.join("probe.sh"), SCRIPT).unwrap();
    fs::write(
        project.path.join("peer.py"),
        format!("SOCKET = {}\n{PEER}", json!(socket)),
    )
    .unwrap();
    let role = json!({"role": {"key": "worker", "title": "Worker"}, "control": {"set": "worker"}});
    let args = bench.start_args(&project, "ALPHA begin", role);
    let features = [&FEATURES[..], &["control", "tasks"]].concat();
    Link::open_with(&bench.core.platform, &features)
        .unwrap()
        .write("agent.start", args);
    bench.finished(&project, "ALPHA", 2);
    for (pid, process) in processes_of(&bench.client, &project.path) {
        let cgroup = fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
        println!(
            "PROBE process {pid} parent {} {:?} {}",
            process.parent,
            process.args,
            cgroup.trim()
        );
    }
    let seen = fs::read_to_string(project.path.join("probe.txt")).unwrap();
    println!("PROBE the shell of the agent:\n{seen}");
    for line in fs::read_to_string(&bench.core.log).unwrap().lines() {
        if line.starts_with("ADE848") {
            println!("PROBE the core: {line}");
        }
    }
    assert!(
        seen.contains("inbox_exit=0"),
        "the worker cannot read its mail"
    );
}
