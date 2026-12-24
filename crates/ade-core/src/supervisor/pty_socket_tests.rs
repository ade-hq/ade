use super::*;
use std::num::NonZeroU16;

use ade_platform::{Containment, LaunchSpec, PipedStdio, Signal, Stage, TraceEvent};
use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::io::AsyncReadExt;

use crate::{
    store::{EndReason, GenerationRecord, GenerationState, TerminalRecord},
    wire::{
        common::Size,
        terminals::{Shell, State, Survivors},
    },
};

#[path = "windows_terminal_tests.rs"]
mod windows_terminal;

const CREDIT: u64 = 65_536;
const PEER_BOUND: Duration = Duration::from_secs(2);

enum Frame {
    Text(Value),
    Bytes {
        kind: u8,
        last: bool,
        stream: u32,
        seq: u64,
        bytes: Vec<u8>,
    },
}

async fn frame(socket: &mut dyn IpcStream) -> std::io::Result<Frame> {
    let length = socket.read_u32().await? as usize;
    assert!((2..=4_194_305).contains(&length));
    let kind = socket.read_u8().await?;
    let mut body = vec![0; length - 1];
    socket.read_exact(&mut body).await?;
    if kind == 0 {
        return Ok(Frame::Text(serde_json::from_slice(&body).unwrap()));
    }
    assert_eq!(kind, 1);
    assert!((17..=65_552).contains(&body.len()));
    assert_eq!(&body[2..4], &[0, 0]);
    assert!(matches!(body[0], 1 | 2));
    Ok(Frame::Bytes {
        kind: body[0],
        last: body[1] == 1,
        stream: u32::from_be_bytes(body[4..8].try_into().unwrap()),
        seq: u64::from_be_bytes(body[8..16].try_into().unwrap()),
        bytes: body.split_off(16),
    })
}

fn read(core: &Core, socket: &mut dyn IpcStream) -> Frame {
    core.runtime
        .block_on(async { tokio::time::timeout(BOUND, frame(socket)).await })
        .expect("terminal frame deadline")
        .expect("native terminal socket")
}

fn response(
    core: &Core,
    socket: &mut dyn IpcStream,
    id: u32,
    mut accept: impl FnMut(Frame),
) -> Value {
    for _ in 0..128 {
        match read(core, socket) {
            Frame::Text(response) if response["t"] == "res" => {
                assert_eq!(response["id"], id, "{response}");
                assert_eq!(response["ok"], true, "{response}");
                return response["result"].clone();
            }
            packet => accept(packet),
        }
    }
    panic!("response {id} did not arrive");
}

fn success(core: &Core, socket: &mut dyn IpcStream, id: u32) -> Value {
    response(core, socket, id, |_| {})
}

fn mutation(id: u32, op: &str, args: Value) -> Value {
    let mut message = request(id, op, args);
    message["op_id"] = json!(Uuid::now_v7());
    message
}

fn create(id: u32, project: &str, args: Value) -> Value {
    mutation(
        id,
        "terminal.create",
        json!({
            "cwd": {"kind": "project", "project_id": project},
            "shell": {"program": "/bin/sh", "args": args}
        }),
    )
}

fn write(
    core: &Core,
    socket: &mut dyn IpcStream,
    id: u32,
    stream: u32,
    data: &str,
    accept: impl FnMut(Frame),
) {
    core.write(
        socket,
        &request(
            id,
            "terminal.input",
            json!({
                "stream": stream, "expect_generation": 1, "data": STANDARD.encode(data)
            }),
        ),
    );
    let result = response(core, socket, id, accept);
    assert_eq!(result["written"], data.len());
}

fn ack(core: &Core, socket: &mut dyn IpcStream, stream: u32, snap: u64, seq: u64) {
    core.write(
        socket,
        &json!({"t": "ntf", "op": "stream.ack",
        "args": {"stream": stream, "snap": snap, "seq": seq}}),
    );
}

fn attach(
    core: &Core,
    socket: &mut dyn IpcStream,
    id: u32,
    terminal: &Value,
    window: u64,
) -> (u32, u64, u64, Vec<u8>) {
    let (stream, snap, seq, screen, _) = attach_as(core, socket, id, terminal, window, "control");
    (stream, snap, seq, screen)
}

fn attach_as(
    core: &Core,
    socket: &mut dyn IpcStream,
    id: u32,
    terminal: &Value,
    window: u64,
    mode: &str,
) -> (u32, u64, u64, Vec<u8>, Option<bool>) {
    core.write(
        socket,
        &request(
            id,
            "terminal.attach",
            json!({
                "terminal_id": terminal, "window_bytes": window, "mode": mode
            }),
        ),
    );
    let result = success(core, socket, id);
    let stream = result["stream"].as_u64().unwrap() as u32;
    let owner = result["size_owner"].as_bool();
    assert_eq!(result["mode_used"], "snapshot");
    let Frame::Text(snapshot) = read(core, socket) else {
        panic!("snapshot event must follow response")
    };
    assert_eq!(snapshot["name"], "stream.snapshot", "{snapshot}");
    assert_eq!(snapshot["stream"], stream);
    let data = &snapshot["data"];
    let size = data["bytes"].as_u64().unwrap() as usize;
    let snap = data["snap"].as_u64().unwrap();
    let seq = data["seq"].as_u64().unwrap();
    let mut screen = Vec::new();
    while screen.len() < size {
        let Frame::Bytes {
            kind,
            last,
            stream: current,
            seq: cut,
            bytes,
        } = read(core, socket)
        else {
            panic!("snapshot chunk")
        };
        assert_eq!((kind, current, cut), (2, stream, seq));
        screen.extend(bytes);
        assert_eq!(last, screen.len() == size);
    }
    ack(core, socket, stream, snap, seq);
    (stream, snap, seq, screen, owner)
}

struct Transcript {
    stream: u32,
    snap: u64,
    seq: u64,
    bytes: Vec<u8>,
}

impl Transcript {
    fn accept(&mut self, frame: Frame) {
        if let Frame::Bytes {
            kind: 1,
            stream,
            seq,
            bytes,
            ..
        } = frame
        {
            assert_eq!((stream, seq), (self.stream, self.seq));
            self.seq += bytes.len() as u64;
            self.bytes.extend(bytes);
        }
    }

    fn until(&mut self, core: &Core, socket: &mut dyn IpcStream, needle: &str) {
        for _ in 0..128 {
            ack(core, socket, self.stream, self.snap, self.seq);
            if String::from_utf8_lossy(&self.bytes).contains(needle) {
                return;
            }
            self.accept(read(core, socket));
        }
        panic!("expected PTY output marker {needle}");
    }
}

#[test]
fn native_terminal_round_trip_and_reattach() {
    let Some(fixture) = SocketGit::new() else {
        return;
    };
    let path = fixture.repository("terminal");
    let project = fixture.seed_project(&path, "terminal");
    let (mut core, _scratch) = fixture.start("/usr/bin/git".into());
    let mut control = ready(&core);
    core.write(&mut *control, &create(2, &project, json!(["-i"])));
    let terminal = success(&core, &mut *control, 2)["terminal"].clone();
    assert_eq!(terminal["state"], "running");
    assert_eq!(terminal["project_id"], project);
    assert_eq!(terminal["cwd"], json!(path));
    let id = terminal["id"].clone();

    let (stream, snap, seq, _) = attach(&core, &mut *control, 3, &id, CREDIT);
    let mut transcript = Transcript {
        stream,
        snap,
        seq,
        bytes: Vec::new(),
    };
    // Use adjacent quoted strings so the input echo cannot satisfy the output check.
    write(
        &core,
        &mut *control,
        4,
        stream,
        "printf 'ade-%s\\n' 'first-marker'\n",
        |packet| transcript.accept(packet),
    );
    transcript.until(&core, &mut *control, "ade-first-marker");

    core.write(
        &mut *control,
        &request(
            5,
            "terminal.resize",
            json!({
                "stream": stream, "expect_generation": 1, "cols": 92, "rows": 37
            }),
        ),
    );
    assert_eq!(
        response(&core, &mut *control, 5, |packet| transcript.accept(packet))["size"],
        json!({"cols":92,"rows":37})
    );
    write(&core, &mut *control, 6, stream, "stty size\n", |packet| {
        transcript.accept(packet)
    });
    transcript.until(&core, &mut *control, "37 92");

    drop(control);
    let mut returning = ready(&core);
    let listed = success_after_list(&core, &mut *returning, &project);
    assert_eq!(listed["process"], terminal["process"]);
    let (stream, snap, seq, screen) = attach(&core, &mut *returning, 2, &id, CREDIT);
    assert!(String::from_utf8_lossy(&screen).contains("ade-first-marker"));
    let mut transcript = Transcript {
        stream,
        snap,
        seq,
        bytes: Vec::new(),
    };
    write(
        &core,
        &mut *returning,
        3,
        stream,
        "printf 'ade-%s\\n' 'live-marker'\n",
        |packet| transcript.accept(packet),
    );
    transcript.until(&core, &mut *returning, "ade-live-marker");
    core.write(
        &mut *returning,
        &mutation(
            4,
            "terminal.close",
            json!({"terminal_id": id, "expect_generation": 1, "grace_ms": 250}),
        ),
    );
    let mut ended = false;
    let result = loop {
        match read(&core, &mut *returning) {
            Frame::Text(frame) if frame["name"] == "stream.ended" => {
                assert_eq!(frame["data"]["reason"], "closed");
                ended = true;
            }
            Frame::Text(frame) if frame["id"] == 4 => break frame,
            _ => {}
        }
    };
    assert!(ended, "stop must end the attached stream");
    assert_eq!(result["result"]["terminal"]["state"], "closed", "{result}");
    let listed = core.request(
        &mut *returning,
        5,
        "terminal.list",
        json!({"project_id": project}),
    );
    assert_eq!(listed["result"]["terminals"], json!([]));
    assert_eq!(core.stop(&mut *returning)["code"], "shutting_down");
}

/// One connection with one attachment, keeping the events it was sent.
struct Seat {
    socket: Box<dyn IpcStream>,
    stream: u32,
    owner: bool,
    events: Vec<Value>,
    next: u32,
}

impl Seat {
    fn open(core: &Core, terminal: &Value, mode: &str) -> Self {
        let mut socket = core.connect();
        core.write(
            &mut *socket,
            &json!({
                "t": "hello",
                "protocol": {"versions": [1]},
                "client": {"name": "size-owner-test", "version": "1"},
                "features": ["size-owner"]
            }),
        );
        let welcome = core.read(&mut *socket);
        assert_eq!(welcome["features"], json!(["size-owner"]), "{welcome}");
        core.wait_initialized(&mut *socket);
        let (stream, _, _, _, owner) = attach_as(core, &mut *socket, 2, terminal, CREDIT, mode);
        Self {
            socket,
            stream,
            owner: owner
                .expect("size_owner in the attach result of a connection that negotiated it"),
            events: Vec::new(),
            next: 3,
        }
    }

    fn call(&mut self, core: &Core, op: &str, args: Value) -> Value {
        let id = self.send(core, op, args);
        self.reply(core, id)
    }

    /// Sends a request on this attachment without waiting for the answer.
    fn send(&mut self, core: &Core, op: &str, mut args: Value) -> u32 {
        let id = self.next;
        self.next += 1;
        args["stream"] = json!(self.stream);
        if op != "terminal.detach" {
            args["expect_generation"] = json!(1);
        }
        core.write(&mut *self.socket, &request(id, op, args));
        id
    }

    fn reply(&mut self, core: &Core, id: u32) -> Value {
        for _ in 0..128 {
            match read(core, &mut *self.socket) {
                Frame::Text(frame) if frame["t"] == "res" => {
                    assert_eq!(frame["id"], id, "{frame}");
                    return frame;
                }
                Frame::Text(frame) => self.events.push(frame),
                Frame::Bytes { .. } => {}
            }
        }
        panic!("response {id} did not arrive");
    }

    fn resize(&mut self, core: &Core, cols: u16, rows: u16, claim: bool) -> Value {
        let mut args = json!({"cols": cols, "rows": rows});
        if claim {
            args["claim"] = json!(true);
        }
        let result = self.call(core, "terminal.resize", args);
        assert_eq!(result["ok"], true, "{result}");
        result["result"]["size"].clone()
    }

    fn type_in(&mut self, core: &Core) {
        let result = self.call(
            core,
            "terminal.input",
            json!({"data": STANDARD.encode("\n")}),
        );
        assert_eq!(result["ok"], true, "{result}");
    }

    /// The next `stream.size_owner` this attachment is sent, in order.
    fn owner_event(&mut self, core: &Core) -> bool {
        loop {
            if let Some(at) = self
                .events
                .iter()
                .position(|event| event["name"] == "stream.size_owner")
            {
                return self.events.remove(at)["data"]["owner"].as_bool().unwrap();
            }
            match read(core, &mut *self.socket) {
                Frame::Text(frame) => self.events.push(frame),
                Frame::Bytes { .. } => {}
            }
        }
    }
}

fn published_size(core: &Core, probe: &mut dyn IpcStream, id: u32, project: &str) -> Value {
    core.request(probe, id, "terminal.list", json!({"project_id": project}))["result"]["terminals"]
        [0]["size"]
        .clone()
}

fn size(cols: u16, rows: u16) -> Value {
    json!({"cols": cols, "rows": rows})
}

/// The size the core publishes once a handover has been applied. A handover
/// follows the owner event on the core's own thread, so it is awaited.
fn size_becomes(core: &Core, probe: &mut dyn IpcStream, id: u32, project: &str, want: Value) {
    let mut seen = Value::Null;
    for turn in 0..100 {
        seen = published_size(core, probe, id + turn, project);
        if seen == want {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("the published size stayed {seen}, wanted {want}");
}

/// A core with one running terminal and a probe connection that lists it.
fn size_scenario(name: &str, run: impl FnOnce(&Core, &mut dyn IpcStream, &str, &Value)) {
    size_scenario_of(name, json!(["-i"]), run);
}

/// The same with the shell's arguments chosen by the test.
fn size_scenario_of(
    name: &str,
    args: Value,
    run: impl FnOnce(&Core, &mut dyn IpcStream, &str, &Value),
) {
    let Some(fixture) = SocketGit::new() else {
        return;
    };
    let path = fixture.repository(name);
    let project = fixture.seed_project(&path, name);
    let (mut core, _scratch) = fixture.start("/usr/bin/git".into());
    let mut probe = ready(&core);
    core.write(&mut *probe, &create(2, &project, args));
    let id = success(&core, &mut *probe, 2)["terminal"]["id"].clone();
    run(&core, &mut *probe, &project, &id);
    assert_eq!(core.stop(&mut *probe)["code"], "shutting_down");
}

#[test]
fn native_terminal_size_first_control_attachment_owns_it() {
    size_scenario("owner-first", |core, probe, project, id| {
        let mut desktop = Seat::open(core, id, "control");
        assert!(desktop.owner);
        assert_eq!(desktop.resize(core, 120, 40, false), size(120, 40));
        assert_eq!(published_size(core, probe, 3, project), size(120, 40));
        // A connection that did not negotiate `size-owner` is told nothing of it.
        let mut plain = ready(core);
        let (_, _, _, _, owner) = attach_as(core, &mut *plain, 2, id, CREDIT, "control");
        assert_eq!(owner, None);
    });
}

#[test]
fn native_terminal_size_marks_precede_output_drawn_at_the_new_size() {
    size_scenario_of(
        "winch-redraw",
        json!([
            "-c",
            r#"trap 'printf "redraw:"; stty size' WINCH
printf 'waiting\n'
while :; do sleep 0.1; done"#
        ]),
        |core, _, _, id| {
            let mut socket = ready(core);
            let (stream, snap, seq, screen) = attach(core, &mut *socket, 3, id, CREDIT);
            let mut transcript = Transcript {
                stream,
                snap,
                seq,
                bytes: screen,
            };
            transcript.until(core, &mut *socket, "waiting\r\n");
            let cut = transcript.seq;
            crate::pty::tests_hook::wait_for_resize_redraw(147, cut);
            core.write(
                &mut *socket,
                &request(
                    4,
                    "terminal.resize",
                    json!({"stream": stream, "expect_generation": 1, "cols": 147, "rows": 37}),
                ),
            );
            let mut mark = None;
            let mut resized = false;
            for _ in 0..128 {
                let packet = read(core, &mut *socket);
                match &packet {
                    Frame::Text(event) if event["name"] == "stream.resized" => {
                        assert_eq!(event["data"]["cols"], 147);
                        assert_eq!(event["data"]["rows"], 37);
                        mark = event["data"]["seq"].as_u64();
                    }
                    Frame::Text(reply) if reply["id"] == 4 => {
                        assert_eq!(reply["result"]["size"], size(147, 37));
                        resized = true;
                    }
                    _ => transcript.accept(packet),
                }
                if resized && String::from_utf8_lossy(&transcript.bytes).contains("redraw:37 147") {
                    assert_eq!(mark, Some(cut), "the redraw must use the new grid");
                    return;
                }
            }
            panic!("no redraw at the new PTY dimensions");
        },
    );
}

#[test]
fn native_terminal_size_of_a_non_owner_does_not_reach_the_pty() {
    size_scenario("owner-fence", |core, probe, project, id| {
        let mut desktop = Seat::open(core, id, "control");
        desktop.resize(core, 120, 40, false);
        let mut phone = Seat::open(core, id, "control");
        assert!(!phone.owner);
        // Stored as the phone's wanted size, answered with the real size.
        assert_eq!(phone.resize(core, 44, 30, false), size(120, 40));
        assert_eq!(published_size(core, probe, 3, project), size(120, 40));
        // And again after the owner changed its own: no back and forth.
        assert_eq!(desktop.resize(core, 130, 41, false), size(130, 41));
        assert_eq!(phone.resize(core, 45, 31, false), size(130, 41));
        assert_eq!(published_size(core, probe, 4, project), size(130, 41));
    });
}

#[test]
fn native_terminal_size_input_moves_the_ownership_and_applies_the_wanted_size() {
    size_scenario("owner-input", |core, probe, project, id| {
        let mut desktop = Seat::open(core, id, "control");
        desktop.resize(core, 120, 40, false);
        let mut phone = Seat::open(core, id, "control");
        phone.resize(core, 44, 30, false);

        phone.type_in(core);
        assert_eq!(published_size(core, probe, 3, project), size(44, 30));
        assert!(phone.owner_event(core));
        assert!(!desktop.owner_event(core));
        // The desktop's own fit is stored only, and claiming takes the size back.
        assert_eq!(desktop.resize(core, 120, 40, false), size(44, 30));
        assert_eq!(desktop.resize(core, 130, 41, true), size(130, 41));
        assert_eq!(published_size(core, probe, 4, project), size(130, 41));
        assert!(desktop.owner_event(core));
        assert!(!phone.owner_event(core));
        // A second input of the same owner changes nothing.
        desktop.type_in(core);
        assert_eq!(published_size(core, probe, 5, project), size(130, 41));
    });
}

#[test]
fn native_terminal_size_owner_detach_applies_the_remaining_views_wanted_size() {
    size_scenario("owner-detach", |core, probe, project, id| {
        let mut desktop = Seat::open(core, id, "control");
        desktop.resize(core, 130, 41, false);
        let mut phone = Seat::open(core, id, "control");
        phone.resize(core, 44, 30, false);
        phone.type_in(core);
        assert_eq!(published_size(core, probe, 3, project), size(44, 30));
        assert!(!desktop.owner_event(core));

        let detached = phone.call(core, "terminal.detach", json!({}));
        assert_eq!(detached["ok"], true, "{detached}");
        assert_eq!(published_size(core, probe, 4, project), size(130, 41));
        assert!(desktop.owner_event(core));
    });
}

#[test]
fn native_terminal_size_a_view_never_owns_it() {
    size_scenario("owner-view", |core, probe, project, id| {
        let mut desktop = Seat::open(core, id, "control");
        desktop.resize(core, 130, 41, false);
        let mut phone = Seat::open(core, id, "control");
        phone.resize(core, 44, 30, false);
        phone.type_in(core);
        // A view attached last is the most recent attachment, yet it cannot
        // claim the size, and the owner's departure does not pass it on.
        let mut viewer = Seat::open(core, id, "view");
        assert!(!viewer.owner);
        let refused = viewer.call(
            core,
            "terminal.resize",
            json!({"cols": 30, "rows": 10, "claim": true}),
        );
        assert_eq!(refused["error"]["code"], "stream_view_only", "{refused}");
        let detached = phone.call(core, "terminal.detach", json!({}));
        assert_eq!(detached["ok"], true, "{detached}");
        assert_eq!(published_size(core, probe, 3, project), size(130, 41));
        assert!(!desktop.owner_event(core));
        assert!(desktop.owner_event(core));

        // With only the view left nobody owns the size.
        let detached = desktop.call(core, "terminal.detach", json!({}));
        assert_eq!(detached["ok"], true, "{detached}");
        let again = viewer.call(core, "terminal.resize", json!({"cols": 30, "rows": 10}));
        assert_eq!(again["error"]["code"], "stream_view_only", "{again}");
        assert!(
            !viewer
                .events
                .iter()
                .any(|event| event["name"] == "stream.size_owner")
        );
        let mut next = Seat::open(core, id, "control");
        assert!(next.owner, "a control attachment owns an unowned size");
        assert_eq!(next.resize(core, 90, 20, false), size(90, 20));
        assert_eq!(published_size(core, probe, 4, project), size(90, 20));
    });
}

#[test]
fn native_terminal_size_passes_on_when_the_owner_connection_closes() {
    size_scenario("owner-close", |core, probe, project, id| {
        let mut owner = Seat::open(core, id, "control");
        owner.resize(core, 120, 40, false);
        let mut older = Seat::open(core, id, "control");
        older.resize(core, 70, 20, false);
        let mut newer = Seat::open(core, id, "control");
        newer.resize(core, 50, 25, false);
        assert!(!older.owner && !newer.owner);
        assert_eq!(published_size(core, probe, 3, project), size(120, 40));

        // The most recently active remaining attachment takes over.
        drop(owner);
        assert!(newer.owner_event(core));
        size_becomes(core, probe, 100, project, size(50, 25));
        drop(newer);
        assert!(older.owner_event(core));
        size_becomes(core, probe, 300, project, size(70, 20));
    });
}

#[test]
fn native_terminal_size_a_resize_waiting_behind_another_is_judged_after_it() {
    size_scenario("owner-order", |core, probe, project, id| {
        let mut desktop = Seat::open(core, id, "control");
        desktop.resize(core, 120, 40, false);
        let mut phone = Seat::open(core, id, "control");
        phone.resize(core, 44, 30, false);

        // The owner's resize is held at the platform call. The phone claims
        // while it waits: the claim is ordered after the held resize, so the
        // phone's size is the one the PTY keeps.
        let gate = crate::pty::tests_hook::park_resize_of(133);
        let held = desktop.send(core, "terminal.resize", json!({"cols": 133, "rows": 41}));
        gate.wait_parked();
        let claimed = phone.send(
            core,
            "terminal.resize",
            json!({"cols": 44, "rows": 30, "claim": true}),
        );
        thread::sleep(Duration::from_millis(300));
        gate.open();
        let held = desktop.reply(core, held);
        assert_eq!(held["ok"], true, "{held}");
        let claimed = phone.reply(core, claimed);
        assert_eq!(claimed["ok"], true, "{claimed}");
        assert_eq!(claimed["result"]["size"], size(44, 30), "{claimed}");
        assert!(phone.owner_event(core));
        size_becomes(core, probe, 100, project, size(44, 30));
        // And it stays: nothing of the former owner lands afterwards.
        thread::sleep(Duration::from_millis(300));
        assert_eq!(published_size(core, probe, 300, project), size(44, 30));
    });
}

#[test]
fn native_terminal_size_input_the_queue_refuses_does_not_claim_the_size() {
    // The child reads nothing, so the writer queue fills and refuses input.
    size_scenario_of(
        "owner-busy",
        json!(["-c", "stty raw -echo; printf raw; exec sleep 30"]),
        |core, probe, project, id| {
            // Until the terminal is raw it drops what the child does not read.
            let mut viewer = ready(core);
            let (stream, snap, seq, bytes, _) =
                attach_as(core, &mut *viewer, 3, id, CREDIT, "view");
            let mut transcript = Transcript {
                stream,
                snap,
                seq,
                bytes,
            };
            transcript.until(core, &mut *viewer, "raw");

            let mut desktop = Seat::open(core, id, "control");
            desktop.resize(core, 120, 40, false);
            let mut phone = Seat::open(core, id, "control");
            phone.resize(core, 44, 30, false);

            let block = STANDARD.encode(vec![b'x'; 65_536]);
            // The queue holds 16 blocks. The kernel takes less than one for a child
            // that reads nothing, so none is written and the other 24 are refused.
            for _ in 0..40 {
                desktop.send(core, "terminal.input", json!({"data": block}));
            }
            // All of them first: the core serves the two connections side by side, and
            // a block still to be refused could take back a size the phone wrongly got.
            for _ in 16..40 {
                let full = loop {
                    match read(core, &mut *desktop.socket) {
                        Frame::Text(frame) if frame["t"] == "res" => break frame,
                        _ => {}
                    }
                };
                assert_eq!(full["error"]["code"], "input_busy", "{full}");
            }
            let refused = phone.call(
                core,
                "terminal.input",
                json!({"data": STANDARD.encode("x")}),
            );
            assert_eq!(refused["error"]["code"], "input_busy", "{refused}");
            // Nothing was admitted, so the size stays the owner's.
            assert_eq!(published_size(core, probe, 3, project), size(120, 40));
            assert!(!phone.owner);
        },
    );
}

/// The terminal's state as the probe lists it, waited for up to 5 s.
fn state_becomes(core: &Core, probe: &mut dyn IpcStream, project: &str, want: &str) {
    let mut seen = Value::Null;
    for turn in 0..100 {
        seen = core.request(
            probe,
            500 + turn,
            "terminal.list",
            json!({"project_id": project}),
        )["result"]["terminals"][0]["state"]
            .clone();
        if seen == want {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("the terminal stayed {seen}, wanted {want}");
}

#[test]
fn native_terminal_size_a_follower_inherits_when_the_owner_leaves_between_generations() {
    size_scenario("owner-respawn", |core, probe, project, id| {
        let mut desktop = Seat::open(core, id, "control");
        desktop.resize(core, 120, 40, false);
        let mut phone = Seat::open(core, id, "control");
        phone.resize(core, 44, 30, false);
        phone.type_in(core);
        assert_eq!(published_size(core, probe, 3, project), size(44, 30));
        assert!(!desktop.owner_event(core));

        // The shell exits while both stay attached; then the phone, which owns
        // the size, leaves. No process runs, yet the desktop must inherit.
        let exit = phone.call(
            core,
            "terminal.input",
            json!({"data": STANDARD.encode("exit\n")}),
        );
        assert_eq!(exit["ok"], true, "{exit}");
        state_becomes(core, probe, project, "exited");
        drop(phone);
        assert!(desktop.owner_event(core));

        // The new generation starts at the size the desktop wants.
        core.write(
            &mut *probe,
            &mutation(
                40,
                "terminal.respawn",
                json!({"terminal_id": id, "expect_generation": 1}),
            ),
        );
        // The reply already carries the elected owner's size: the generation
        // was spawned at it, not at the departed phone's 44x30.
        let reply = success(core, probe, 40);
        assert_eq!(reply["terminal"]["size"], size(120, 40), "{reply}");
        size_becomes(core, probe, 100, project, size(120, 40));
    });
}

fn success_after_list(core: &Core, socket: &mut dyn IpcStream, project: &str) -> Value {
    core.request(socket, 10, "terminal.list", json!({"project_id": project}))["result"]["terminals"]
        [0]
    .clone()
}

#[test]
fn native_terminal_reattach_restores_all_scrollback_rows() {
    let Some(fixture) = SocketGit::new() else {
        return;
    };
    let path = fixture.repository("scrollback");
    let project = fixture.seed_project(&path, "scrollback");
    let (mut core, _scratch) = fixture.start("/usr/bin/git".into());
    let mut owner = ready(&core);
    core.write(&mut *owner, &create(2, &project, json!([
        "-c", "stty -echo; printf 'row-000'; read -r start; i=1; while [ \"$i\" -lt 96 ]; do printf '\\nrow-%03d' \"$i\"; i=$((i+1)); done; read -r end"
    ])));
    let terminal = success(&core, &mut *owner, 2)["terminal"].clone();
    let id = &terminal["id"];
    let (stream, snap, seq, screen) = attach(&core, &mut *owner, 3, id, CREDIT);
    let mut transcript = Transcript {
        stream,
        snap,
        seq,
        bytes: screen,
    };
    transcript.until(&core, &mut *owner, "row-000");
    write(&core, &mut *owner, 4, stream, "start\n", |packet| {
        transcript.accept(packet)
    });
    transcript.until(&core, &mut *owner, "row-095");
    drop(owner);

    let mut returning = ready(&core);
    let (_, _, cut, replay) = attach(&core, &mut *returning, 2, id, CREDIT);
    assert_eq!(cut, transcript.seq);
    let rows = NonZeroU16::new(terminal["size"]["rows"].as_u64().unwrap() as u16).unwrap();
    let cols = NonZeroU16::new(terminal["size"]["cols"].as_u64().unwrap() as u16).unwrap();
    let mut display = vt100::Parser::new(rows, cols, 1000);
    display.process(&replay);

    let mut restored = Vec::new();
    let mut offset = display.screen().scrollback_len();
    while offset > 0 {
        display.screen_mut().set_scrollback(offset);
        let count = offset.min(usize::from(rows.get()));
        restored.extend(display.screen().rows(0, cols.get()).take(count));
        offset -= count;
    }
    display.screen_mut().set_scrollback(0);
    restored.extend(display.screen().rows(0, cols.get()));
    let printed: Vec<_> = (0..96).map(|n| format!("row-{n:03}")).collect();
    assert_eq!(restored, printed, "reattach must restore every printed row");
    let mut stopper = ready(&core);
    assert_eq!(core.stop(&mut *stopper)["code"], "shutting_down");
}

fn set_history(id: u32, project: &str, lines: u32) -> Value {
    let args = json!({"id": "terminal_history_lines", "project_id": project, "value": lines});
    request(id, "settings.set", args)
}

/// The `history_lines` of a fresh `view` attachment (core-ipc 4.5.4).
fn history_lines(core: &Core, terminal: &Value) -> Value {
    let mut viewer = ready(core);
    let args = json!({"terminal_id": terminal, "window_bytes": CREDIT, "mode": "view"});
    core.write(&mut *viewer, &request(2, "terminal.attach", args));
    success(core, &mut *viewer, 2)["history_lines"].clone()
}

#[test]
fn native_terminal_keeps_the_history_its_project_had_when_it_started() {
    let Some(fixture) = SocketGit::new() else {
        return;
    };
    let path = fixture.repository("history");
    let project = fixture.seed_project(&path, "history");
    let (mut core, _scratch) = fixture.start("/usr/bin/git".into());
    let mut owner = ready(&core);
    core.write(&mut *owner, &request(2, "project.list", json!({})));
    let listed = success(&core, &mut *owner, 2);
    assert_eq!(listed["projects"][0]["terminal_history_lines"], 1000);

    // Past the bound of core-ipc 24.1 the setting refuses it (core-ipc 20).
    core.write(&mut *owner, &set_history(3, &project, 10_001));
    let refused = loop {
        if let Frame::Text(message) = read(&core, &mut *owner)
            && message["t"] == "res"
        {
            break message;
        }
    };
    assert_eq!(refused["id"], 3, "{refused}");
    assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
    core.write(&mut *owner, &set_history(4, &project, 40));
    let set = success(&core, &mut *owner, 4);
    assert_eq!(set["value"], 40);

    core.write(&mut *owner, &create(5, &project, json!([
        "-c", "stty -echo; printf 'row-000'; read -r start; i=1; while [ \"$i\" -lt 200 ]; do printf '\\nrow-%03d' \"$i\"; i=$((i+1)); done; read -r end"
    ])));
    let terminal = success(&core, &mut *owner, 5)["terminal"].clone();
    let id = &terminal["id"];
    let (stream, snap, seq, screen) = attach(&core, &mut *owner, 6, id, CREDIT);
    let mut transcript = Transcript {
        stream,
        snap,
        seq,
        bytes: screen,
    };
    transcript.until(&core, &mut *owner, "row-000");
    write(&core, &mut *owner, 7, stream, "start\n", |packet| {
        transcript.accept(packet)
    });
    transcript.until(&core, &mut *owner, "row-199");

    // A later value is for terminals started after it (core-ipc 24.1).
    core.write(&mut *owner, &set_history(8, &project, 60));
    success(&core, &mut *owner, 8);
    assert_eq!(history_lines(&core, id), 40);
    core.write(
        &mut *owner,
        &create(9, &project, json!(["-c", "read -r end"])),
    );
    let later = success(&core, &mut *owner, 9)["terminal"].clone();
    assert_eq!(history_lines(&core, &later["id"]), 60);
    drop(owner);

    let mut returning = ready(&core);
    let (_, _, cut, replay) = attach(&core, &mut *returning, 2, id, CREDIT);
    assert_eq!(cut, transcript.seq);
    let rows = NonZeroU16::new(terminal["size"]["rows"].as_u64().unwrap() as u16).unwrap();
    let cols = NonZeroU16::new(terminal["size"]["cols"].as_u64().unwrap() as u16).unwrap();
    let mut display = vt100::Parser::new(rows, cols, 1000);
    display.process(&replay);
    let mut restored = Vec::new();
    let mut offset = display.screen().scrollback_len();
    while offset > 0 {
        display.screen_mut().set_scrollback(offset);
        let count = offset.min(usize::from(rows.get()));
        restored.extend(display.screen().rows(0, cols.get()).take(count));
        offset -= count;
    }
    display.screen_mut().set_scrollback(0);
    restored.extend(display.screen().rows(0, cols.get()));
    let printed: Vec<_> = (0..200).map(|n| format!("row-{n:03}")).collect();
    let kept = 40 + usize::from(rows.get());
    assert_eq!(
        restored,
        printed[printed.len() - kept..],
        "a reattach restores the 40 history rows of the project and the screen"
    );
    let mut stopper = ready(&core);
    assert_eq!(core.stop(&mut *stopper)["code"], "shutting_down");
}

struct RenderHold {
    entered: mpsc::Sender<()>,
    release: Mutex<Option<mpsc::Receiver<()>>>,
}

impl TraceSink for RenderHold {
    fn event(&self, event: &TraceEvent) {
        // The test holds the stream guard at its query marker to model a long
        // render without relying on the host's speed. No other trace is held.
        if event.stage == Stage::Core("query_seen")
            && let Some(release) = self.release.lock().unwrap().take()
        {
            self.entered.send(()).unwrap();
            let _ = release.recv_timeout(BOUND);
        }
    }
}

#[test]
fn native_terminal_ack_leaves_another_connection_responsive() {
    let (entered, rendering) = mpsc::channel();
    let (release, hold) = mpsc::channel();
    let Some(fixture) = SocketGit::with_trace_sinks(vec![Arc::new(RenderHold {
        entered,
        release: Mutex::new(Some(hold)),
    })]) else {
        return;
    };
    let path = fixture.repository("render");
    let project = fixture.seed_project(&path, "render");
    let (mut core, _scratch) = fixture.start("/usr/bin/git".into());
    let mut owner = ready(&core);
    core.write(&mut *owner, &create(2, &project, json!([
        "-c", "stty -echo; read -r first; head -c 131072 /dev/zero | tr '\\000' X; read -r second; head -c 524288 /dev/zero | tr '\\000' Y; printf '\\033[5n'; read -r end"
    ])));
    let id = success(&core, &mut *owner, 2)["terminal"]["id"].clone();
    let mut viewer = ready(&core);
    let (stream, snap, initial, _) = attach(&core, &mut *viewer, 2, &id, CREDIT);
    let (control, _, _, _) = attach(&core, &mut *owner, 3, &id, CREDIT);
    let mut observer = ready(&core);
    write(&core, &mut *owner, 4, control, "first\n", |_| {});
    let mut transcript = Transcript {
        stream,
        snap,
        seq: initial,
        bytes: Vec::new(),
    };
    while transcript.seq < initial + CREDIT {
        transcript.accept(read(&core, &mut *viewer));
    }
    assert_eq!(transcript.seq, initial + CREDIT);

    // Keep the acknowledgement back until the second burst holds the renderer.
    write(&core, &mut *owner, 5, control, "second\n", |_| {});
    rendering
        .recv_timeout(BOUND)
        .expect("renderer has the stream lock");
    ack(&core, &mut *viewer, stream, snap, transcript.seq);
    // Give the viewer's already-written notification a turn on the socket loop.
    thread::sleep(Duration::from_millis(100));
    core.write(&mut *observer, &request(2, "core.status", json!({})));
    let responded = core
        .runtime
        .block_on(async { tokio::time::timeout(PEER_BOUND, frame(&mut *observer)).await });
    release.send(()).unwrap();
    let Frame::Text(status) = responded
        .expect("another connection must respond while the ack waits for the renderer")
        .unwrap()
    else {
        panic!("expected the observer's status response")
    };
    assert_eq!(
        (status["id"].as_u64(), status["ok"].as_bool()),
        (Some(2), Some(true))
    );
    // The delayed acknowledgement still opens another contiguous credit window.
    while transcript.seq < initial + 2 * CREDIT {
        transcript.accept(read(&core, &mut *viewer));
    }
    assert_eq!(transcript.seq, initial + 2 * CREDIT);
    assert_eq!(core.stop(&mut *observer)["code"], "shutting_down");
}

#[test]
fn native_terminal_blocked_input_leaves_the_same_socket_free() {
    let Some(fixture) = SocketGit::new() else {
        return;
    };
    let path = fixture.repository("input");
    let project = fixture.seed_project(&path, "input");
    let (mut core, _scratch) = fixture.start("/usr/bin/git".into());
    let mut window = ready(&core);
    core.write(
        &mut *window,
        &create(
            2,
            &project,
            json!([
                "-c",
                "stty -icanon echo min 1 time 0; printf 'paste-ready\\n'; exec sleep 20"
            ]),
        ),
    );
    let blocked = success(&core, &mut *window, 2)["terminal"]["id"].clone();
    let (blocked, snap, seq, screen) = attach(&core, &mut *window, 3, &blocked, CREDIT);
    let mut transcript = Transcript {
        stream: blocked,
        snap,
        seq,
        bytes: screen,
    };
    transcript.until(&core, &mut *window, "paste-ready");

    core.write(
        &mut *window,
        &create(
            4,
            &project,
            json!([
                "-c",
                "stty -echo; read -r line; printf 'other:%s\\n' \"$line\"; read -r end"
            ]),
        ),
    );
    let other_id = success(&core, &mut *window, 4)["terminal"]["id"].clone();
    let (other, _, _, _) = attach(&core, &mut *window, 5, &other_id, CREDIT);
    core.write(&mut *window, &request(6, "terminal.input", json!({
        "stream": blocked, "expect_generation": 1, "data": STANDARD.encode(vec![b'a'; 65_536])
    })));
    transcript.until(&core, &mut *window, "aaaaaaaa");
    core.write(
        &mut *window,
        &request(
            7,
            "terminal.input",
            json!({
                "stream": other, "expect_generation": 1, "data": STANDARD.encode(b"hello\n")
            }),
        ),
    );
    core.write(
        &mut *window,
        &request(
            8,
            "terminal.resize",
            json!({
                "stream": other, "expect_generation": 1, "cols": 90, "rows": 25
            }),
        ),
    );
    core.write(
        &mut *window,
        &request(
            9,
            "terminal.attach",
            json!({
                "terminal_id": other_id, "mode": "view"
            }),
        ),
    );
    core.write(
        &mut *window,
        &request(
            10,
            "events.subscribe",
            json!({
                "topics": ["terminals"], "project_id": project, "snapshot": true
            }),
        ),
    );

    core.runtime
        .block_on(async {
            tokio::time::timeout(PEER_BOUND, async {
                let mut pending = [7, 8, 9, 10]
                    .into_iter()
                    .collect::<std::collections::BTreeSet<_>>();
                let mut output = Vec::new();
                while !pending.is_empty()
                    || !String::from_utf8_lossy(&output).contains("other:hello")
                {
                    match frame(&mut *window).await.unwrap() {
                        Frame::Text(response) if response["t"] == "res" => {
                            let id = response["id"].as_u64().unwrap();
                            assert!(
                                pending.remove(&id),
                                "the paste must still be pending: {response}"
                            );
                            assert_eq!(response["ok"], true, "{response}");
                            if id == 7 {
                                assert_eq!(response["result"]["written"], 6, "{response}");
                            }
                        }
                        Frame::Bytes {
                            kind: 1,
                            stream,
                            bytes,
                            ..
                        } if stream == other => {
                            output.extend(bytes);
                        }
                        _ => {}
                    }
                }
            })
            .await
        })
        .expect("the second terminal must receive input while the paste is blocked");
    // Stop on its own socket so the pending paste response cannot precede bye.
    let mut stopper = ready(&core);
    assert_eq!(core.stop(&mut *stopper)["code"], "shutting_down");
}

#[test]
fn native_terminal_credit_and_a_paused_reader() {
    let Some(fixture) = SocketGit::new() else {
        return;
    };
    let path = fixture.repository("credit");
    let project = fixture.seed_project(&path, "credit");
    let (mut core, _scratch) = fixture.start("/usr/bin/git".into());
    let mut owner = ready(&core);
    // A gate controlled by PTY input makes output begin only after the
    // attachment exists. The child emits more than one credit window.
    core.write(&mut *owner, &create(2, &project, json!([
        "-c", "stty -echo; read -r start; head -c 1048576 /dev/zero | tr '\\000' X; printf '\\nDONE\\n'; read -r end"
    ])));
    let id = success(&core, &mut *owner, 2)["terminal"]["id"].clone();
    let mut viewer = ready(&core);
    let (stream, snap, mut seq, _) = attach(&core, &mut *viewer, 2, &id, CREDIT);
    let (write_stream, _, _, _) = attach(&core, &mut *owner, 3, &id, CREDIT);
    write(&core, &mut *owner, 4, write_stream, "start\n", |_| {});
    let initial = seq;
    let mut observer = ready(&core);
    let mut head = 0;
    let deadline = Instant::now() + BOUND;
    while head < initial + 1_048_576 {
        assert!(
            Instant::now() < deadline,
            "the PTY must drain without a view reading"
        );
        head = success_after_list(&core, &mut *observer, &project)["seq_head"]
            .as_u64()
            .unwrap();
        if head < initial + 1_048_576 {
            thread::sleep(Duration::from_millis(20));
        }
    }
    // The 64 KiB window fits in a Unix socket. Add a second attachment with
    // a 1 MiB window to leave a frame blocked in the socket for over one second.
    let mut paused = ready(&core);
    core.write(&mut *paused, &request(2, "terminal.attach", json!({
        "terminal_id": id, "window_bytes": 1_048_576,
        "resume": {"epoch": success_after_list(&core, &mut *observer, &project)["output_epoch"], "seq": initial}
    })));
    let replay = success(&core, &mut *paused, 2);
    assert_eq!(replay["mode_used"], "replay");
    thread::sleep(Duration::from_millis(1_300));
    let mut replayed = 0;
    while replayed < 1_048_576 {
        let packet = core
            .runtime
            .block_on(async { tokio::time::timeout(BOUND, frame(&mut *paused)).await })
            .expect("paused reader did not resume")
            .expect("paused reader lost its connection");
        let Frame::Bytes {
            kind: 1,
            seq,
            bytes,
            ..
        } = packet
        else {
            panic!("a paused reader must receive its queued output")
        };
        assert_eq!(seq, initial + replayed);
        replayed += bytes.len() as u64;
    }
    drop(paused);

    while seq - initial < CREDIT {
        let Frame::Bytes {
            kind: 1,
            stream: current,
            seq: start,
            bytes,
            ..
        } = read(&core, &mut *viewer)
        else {
            panic!("credit window output")
        };
        assert_eq!((current, start), (stream, seq));
        seq += bytes.len() as u64;
    }
    assert_eq!(seq - initial, CREDIT, "no second window before ack");
    let received = core.runtime.block_on(async {
        tokio::time::timeout(Duration::from_millis(200), viewer.read_u8()).await
    });
    assert!(
        received.is_err(),
        "no second window before ack: {received:?}"
    );
    ack(&core, &mut *viewer, stream, snap, seq);
    let mut transcript = Transcript {
        stream,
        snap,
        seq,
        bytes: Vec::new(),
    };
    transcript.until(&core, &mut *viewer, "DONE\r\n");
    drop(viewer);
    drop(owner);
    let mut stop = ready(&core);
    assert_eq!(core.stop(&mut *stop)["code"], "shutting_down");
}

struct GitHold {
    launcher: PathBuf,
    armed: PathBuf,
    entered: PathBuf,
    release: PathBuf,
}

impl GitHold {
    fn new(fixture: &mut SocketGit, project: &Path) -> Self {
        let root = fixture.scratch.path();
        let hold = Self {
            launcher: root.join("held-git"),
            armed: root.join("git-armed"),
            entered: root.join("git-entered"),
            release: root.join("git-release"),
        };
        ade_platform::fixture_fs::write_script(
            &hold.launcher,
            r#"#!/bin/sh
if [ "$PWD" = "$ADE_PTY_HELD_REPO" ] && [ -f "$ADE_PTY_ARMED" ]; then
    case " $* " in
        *" worktree list "*)
            : > "$ADE_PTY_ENTERED"
            for i in $(seq 1 350); do
                [ -f "$ADE_PTY_RELEASE" ] && exec /usr/bin/git "$@"
                sleep 0.02
            done
            exit 1
            ;;
    esac
fi
exec /usr/bin/git "$@"
"#,
            0o700,
        )
        .unwrap();
        assert!(
            Command::new("/usr/bin/chmod")
                .arg("700")
                .arg(&hold.launcher)
                .status()
                .unwrap()
                .success()
        );
        for (key, path) in [
            ("ADE_PTY_HELD_REPO", project),
            ("ADE_PTY_ARMED", hold.armed.as_path()),
            ("ADE_PTY_ENTERED", hold.entered.as_path()),
            ("ADE_PTY_RELEASE", hold.release.as_path()),
        ] {
            fixture.environment.set(key, path);
        }
        hold
    }

    fn block(&self, core: &Core, socket: &mut dyn IpcStream, project: &str) {
        fs::write(&self.armed, "").unwrap();
        core.write(
            socket,
            &request(2, "worktree.list", json!({"project_id": project})),
        );
        let deadline = Instant::now() + BOUND;
        while !self.entered.is_file() {
            assert!(
                Instant::now() < deadline,
                "Git did not reach its worktree list"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn release(&self) {
        fs::write(&self.release, "").unwrap();
    }
}

impl Drop for GitHold {
    fn drop(&mut self) {
        let _ = fs::write(&self.release, "");
    }
}

#[test]
fn native_terminal_create_uses_the_concurrent_repository_lane() {
    let Some(mut fixture) = SocketGit::new() else {
        return;
    };
    let first = fixture.repository("first");
    let first_id = fixture.seed_project(&first, "first");
    let second = fixture.repository("second");
    let second_id = fixture.seed_project(&second, "second");
    let hold = GitHold::new(&mut fixture, &first);
    let (mut core, _scratch) = fixture.start(hold.launcher.clone());
    let mut socket = ready(&core);
    hold.block(&core, &mut *socket, &first_id);
    core.write(&mut *socket, &create(3, &first_id, json!(["-i"])));
    core.write(&mut *socket, &create(4, &second_id, json!(["-i"])));
    let result = core.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(3), frame(&mut *socket)).await
    });
    hold.release();
    let Frame::Text(result) = result
        .expect("project B's terminal must start while project A's Git is held")
        .unwrap()
    else {
        panic!("expected terminal creation response")
    };
    assert_eq!(result["id"], 4, "{result}");
    assert_eq!(result["result"]["terminal"]["project_id"], second_id);
    let responses: Vec<_> = (0..2).map(|_| core.read(&mut *socket)).collect();
    assert!(
        responses.iter().any(|response| response["id"] == 3
            && response["result"]["terminal"]["project_id"] == first_id),
        "{responses:?}"
    );
    assert_eq!(core.stop(&mut *socket)["code"], "shutting_down");
}

#[test]
fn native_terminal_stops_before_a_blocked_repository_request_drains() {
    let Some(mut fixture) = SocketGit::new() else {
        return;
    };
    let config = &fixture.platform.paths.dirs().config;
    fixture.platform.paths.ensure_private_dir(config).unwrap();
    fs::write(config.join("config.toml"), "stop_grace_ms = 250\n").unwrap();
    let first = fixture.repository("first");
    let first_id = fixture.seed_project(&first, "first");
    let hold = GitHold::new(&mut fixture, &first);
    let (core, _scratch) = fixture.start(hold.launcher.clone());
    let mut git = ready(&core);
    let mut owner = ready(&core);
    core.write(&mut *owner, &create(2, &first_id, json!(["-i"])));
    let id = success(&core, &mut *owner, 2)["terminal"]["id"].clone();
    attach(&core, &mut *owner, 3, &id, CREDIT);
    hold.block(&core, &mut *git, &first_id);

    let lifetime = core.client.lifetime.clone();
    let stopper = thread::spawn(move || lifetime.stop(SHUTDOWN_BUDGET));
    let ended = core.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                if let Frame::Text(message) = frame(&mut *owner).await?
                    && message["name"] == "stream.ended"
                {
                    return Ok::<_, std::io::Error>(message);
                }
            }
        })
        .await
    });
    hold.release();
    assert_eq!(
        ended
            .expect("terminal stops before the blocked Git request is released")
            .unwrap()["data"]["reason"],
        "core_stopping"
    );
    assert!(matches!(
        stopper.join().unwrap().unwrap(),
        ade_platform::Stopped::Graceful
    ));
}

#[test]
fn native_restart_rechecks_the_recorded_tree_and_leaves_unrelated_processes_running() {
    let Some(fixture) = SocketGit::new() else {
        return;
    };
    let cwd = fixture.repository("recovery");
    let project = fixture.seed_project(&cwd, "recovery");
    // The old instance holds two real shell processes. Only the former
    // terminal's identity belongs to the durable generation.
    let old = ade_platform::native(PlatformConfig {
        root_override: Some(fixture.scratch.path().to_owned()),
        instance_suffix: Some("ptyold".into()),
        ..PlatformConfig::default()
    })
    .unwrap();
    let id = Uuid::now_v7().to_string();
    let launch = |tag| LaunchSpec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "exec sleep 20".into()],
        cwd: cwd.clone(),
        env: fixture.environment.clone(),
        tag,
        sandbox: None,
    };
    let stdio = PipedStdio {
        stdin: false,
        stdout: false,
        stderr: false,
    };
    let survivor = old
        .processes
        .spawn_piped(&launch(format!("{id}:1")), stdio)
        .unwrap()
        .tree;
    let unrelated = old
        .processes
        .spawn_piped(&launch("unrelated".into()), stdio)
        .unwrap()
        .tree;
    let tree = survivor.record().unwrap();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut db = Store::open(fixture.platform.paths.as_ref(), &guard).unwrap();
    let cwd_canonical = fixture.platform.paths.canonicalize(&cwd).unwrap();
    let unit_kind = match tree.containment {
        Containment::Cgroup { .. } => UnitKind::Cgroup,
        Containment::Job => UnitKind::Job,
        Containment::Session { .. } => UnitKind::Session,
    };
    let at = now();
    db.apply(&[
        Change::PutTerminal(&TerminalRecord {
            id: id.clone(),
            project_id: Some(project.clone()),
            worktree_id: None,
            cwd: cwd.to_str().unwrap().into(),
            cwd_canonical: cwd_canonical.clone(),
            shell: Shell {
                program: "/bin/sh".into(),
                args: vec![],
            },
            env_names: vec![],
            title_user: None,
            size: Size {
                cols: 100,
                rows: 30,
            },
            state: State::Running,
            generation: 1,
            position: 0,
            created_at: at,
            updated_at: at,
            closed_at: None,
        }),
        Change::PutGeneration(&GenerationRecord {
            terminal_id: id.clone(),
            n: 1,
            op_id: None,
            state: GenerationState::Running,
            boot: old.processes.boot_id(),
            process: Some(survivor.identity().clone()),
            tree: Some(tree.clone()),
            unit_kind,
            cwd_canonical,
            core_instance: Uuid::now_v7().to_string(),
            started_at: at,
            ended_at: None,
            end_reason: None,
            exit_status: None,
            forced: None,
            final_seq: None,
            survivors: Survivors::None,
        }),
    ])
    .unwrap();
    drop(db);
    drop(guard);

    let (mut core, _scratch) = fixture.start("/usr/bin/git".into());
    let mut socket = ready(&core);
    assert!(
        survivor.wait(Duration::from_secs(2)).unwrap().is_some(),
        "startup must find and kill the exact recorded process"
    );
    assert!(
        unrelated.try_wait().unwrap().is_none(),
        "an unrelated process must survive recheck"
    );
    let listed = success_after_list(&core, &mut *socket, &project);
    assert_eq!(listed["id"], id);
    assert_eq!(listed["state"], "lost");
    assert_eq!(listed["exit"]["reason"], "core_crash");
    if unit_kind == UnitKind::Session {
        assert_eq!(listed["survivors"], "possible");
    }
    assert_eq!(core.stop(&mut *socket)["code"], "shutting_down");
    let guard = core.client.lifetime.acquire_instance().unwrap();
    let db = Store::open(core.client.paths.as_ref(), &guard).unwrap();
    let recovered = db.generation(&id, 1).unwrap().unwrap();
    assert_eq!(recovered.end_reason, Some(EndReason::CoreCrash));
    assert_eq!(recovered.tree.unwrap().root, tree.root);
    unrelated.signal(Signal::Kill).unwrap();
}

#[test]
fn probe_a_fixed_wait() {
    // The child reads nothing, so the writer queue fills and refuses input.
    size_scenario_of(
        "owner-busy",
        json!(["-c", "stty raw -echo; exec sleep 30"]),
        |core, probe, project, id| {
            let mut desktop = Seat::open(core, id, "control");
            desktop.resize(core, 120, 40, false);
            let mut phone = Seat::open(core, id, "control");
            phone.resize(core, 44, 30, false);

            let block = STANDARD.encode(vec![b'x'; 65_536]);
            // More than the kernel holds for a child that reads nothing plus the
            // queue's limit; the core takes the requests on its own threads, so
            // give them time to be admitted before the phone types.
            for _ in 0..40 {
                desktop.send(core, "terminal.input", json!({"data": block}));
            }
            thread::sleep(Duration::from_secs(2));
            let refused = phone.call(
                core,
                "terminal.input",
                json!({"data": STANDARD.encode("x")}),
            );
            assert_eq!(refused["error"]["code"], "input_busy", "{refused}");
            // Nothing was admitted, so the size stays the owner's.
            assert_eq!(published_size(core, probe, 3, project), size(120, 40));
            assert!(!phone.owner);
        },
    );
}

#[test]
fn probe_b_first_answer() {
    // The child reads nothing, so the writer queue fills and refuses input.
    size_scenario_of(
        "owner-busy",
        json!(["-c", "stty raw -echo; printf raw; exec sleep 30"]),
        |core, probe, project, id| {
            // Until the terminal is raw it drops what the child does not read.
            let mut viewer = ready(core);
            let (stream, snap, seq, bytes, _) =
                attach_as(core, &mut *viewer, 3, id, CREDIT, "view");
            let mut transcript = Transcript {
                stream,
                snap,
                seq,
                bytes,
            };
            transcript.until(core, &mut *viewer, "raw");

            let mut desktop = Seat::open(core, id, "control");
            desktop.resize(core, 120, 40, false);
            let mut phone = Seat::open(core, id, "control");
            phone.resize(core, 44, 30, false);

            let block = STANDARD.encode(vec![b'x'; 65_536]);
            // More than the kernel holds for a child that reads nothing plus the
            // queue's limit. The kernel takes less than one block, so none is
            // written, and the first answer is that the queue is full.
            for _ in 0..40 {
                desktop.send(core, "terminal.input", json!({"data": block}));
            }
            let full = loop {
                match read(core, &mut *desktop.socket) {
                    Frame::Text(frame) if frame["t"] == "res" => break frame,
                    _ => {}
                }
            };
            assert_eq!(full["error"]["code"], "input_busy", "{full}");
            let refused = phone.call(
                core,
                "terminal.input",
                json!({"data": STANDARD.encode("x")}),
            );
            assert_eq!(refused["error"]["code"], "input_busy", "{refused}");
            // Nothing was admitted, so the size stays the owner's.
            assert_eq!(published_size(core, probe, 3, project), size(120, 40));
            assert!(!phone.owner);
        },
    );
}

#[test]
fn probe_c_every_answer() {
    // The child reads nothing, so the writer queue fills and refuses input.
    size_scenario_of(
        "owner-busy",
        json!(["-c", "stty raw -echo; printf raw; exec sleep 30"]),
        |core, probe, project, id| {
            // Until the terminal is raw it drops what the child does not read.
            let mut viewer = ready(core);
            let (stream, snap, seq, bytes, _) =
                attach_as(core, &mut *viewer, 3, id, CREDIT, "view");
            let mut transcript = Transcript {
                stream,
                snap,
                seq,
                bytes,
            };
            transcript.until(core, &mut *viewer, "raw");

            let mut desktop = Seat::open(core, id, "control");
            desktop.resize(core, 120, 40, false);
            let mut phone = Seat::open(core, id, "control");
            phone.resize(core, 44, 30, false);

            let block = STANDARD.encode(vec![b'x'; 65_536]);
            // The queue holds 16 blocks. The kernel takes less than one for a child
            // that reads nothing, so none is written and the other 24 are refused.
            for _ in 0..40 {
                desktop.send(core, "terminal.input", json!({"data": block}));
            }
            // All of them first: the core serves the two connections side by side, and
            // a block still to be refused could take back a size the phone wrongly got.
            for _ in 16..40 {
                let full = loop {
                    match read(core, &mut *desktop.socket) {
                        Frame::Text(frame) if frame["t"] == "res" => break frame,
                        _ => {}
                    }
                };
                assert_eq!(full["error"]["code"], "input_busy", "{full}");
            }
            let refused = phone.call(
                core,
                "terminal.input",
                json!({"data": STANDARD.encode("x")}),
            );
            assert_eq!(refused["error"]["code"], "input_busy", "{refused}");
            // Nothing was admitted, so the size stays the owner's.
            assert_eq!(published_size(core, probe, 3, project), size(120, 40));
            assert!(!phone.owner);
        },
    );
}
