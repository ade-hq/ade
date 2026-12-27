//! One client at a time in an account's folder, and each to its own end (accounts.md 1.5).
//!
//! Claude Code renews a saved sign-in that has run out at whatever it is asked, and the old one is
//! used up as soon as the service has the request. A client that is cut off before the answer
//! leaves the account signed out. So the core may stop waiting for a client, but it never stops
//! the client.

use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use ade_platform::{
    ExitStatus, LaunchSpec, PipedStdio, Platform, ProcessSupervisor, Signal, Stage, Trace,
};

use super::probe::STOP_GRACE;

/// Claude Code gives a renewal up after 30 s and may try once more. A client that runs longer than
/// both is told in the trace, and goes on.
const ENDLESS: Duration = Duration::from_secs(90);
/// How long the input stays open after an answer that leaves a renewal possible. With a closed one
/// the client leaves 2 s after its answer. The renewal began before the answer, and the client gives
/// it up after 30 s.
const HOLD: Duration = Duration::from_secs(31);
/// With a closed input the client leaves this long after its answer.
const LEAVES: Duration = Duration::from_secs(2);
/// A client that is held has left by then.
pub(super) const HELD: Duration = Duration::from_secs(35);
/// How soon an answer is seen while the input is open.
const LOOK: Duration = Duration::from_millis(20);
/// How long after its answer the client may save the time of the numbers. It took up to 66 ms.
const SAVES: Duration = Duration::from_secs(1);
/// How long the rest of the output may take after the client's end.
const OUTPUT_END: Duration = Duration::from_secs(2);
/// How soon a stop of the core ends the wait for a client.
pub(super) const STOP_LOOK: Duration = Duration::from_millis(50);

#[derive(Default)]
struct State {
    /// The folders with a client, and whether nobody waits for it any more.
    taken: HashMap<PathBuf, bool>,
    /// Those of them whose client has answered and ends after `HOLD`.
    held: HashSet<PathBuf>,
    /// Those whose client has answered and only waits to be asked one more thing.
    lingering: HashSet<PathBuf>,
    /// Folders for whose client somebody waits who cannot use that last answer.
    wanted: HashSet<PathBuf>,
    stopping: bool,
}

/// The folders in which a client of the core runs now.
#[derive(Default)]
pub(crate) struct Folders {
    state: Mutex<State>,
    freed: Condvar,
}

/// The right to run a client in one folder. It ends with this value.
pub(super) struct Turn {
    folders: Arc<Folders>,
    folder: PathBuf,
    /// The service has just proved the sign-in: the client has nothing to renew.
    proved: bool,
}

impl Turn {
    /// The same turn for a client that a stop of the core may cut off, since the service has just
    /// proved the sign-in and nothing is left to renew (accounts.md 1.5, rule 6).
    pub(super) fn proved(mut self) -> Self {
        self.proved = true;
        self
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut state = self.folders.state.lock().expect("folders poisoned");
        state.taken.remove(&self.folder);
        state.held.remove(&self.folder);
        state.lingering.remove(&self.folder);
        state.wanted.remove(&self.folder);
        self.folders.freed.notify_all();
    }
}

impl Folders {
    /// The turn in `folder`, once no other client of the core runs there. `None` when one still
    /// does at `until`, when one was left alone there, or when the core is stopping. A client that
    /// only waits to be asked one more thing gives way at once.
    pub(super) fn enter(self: &Arc<Self>, folder: &Path, until: Instant) -> Option<Turn> {
        let mut state = self.state.lock().expect("folders poisoned");
        if state.taken.contains_key(folder) {
            state.wanted.insert(folder.to_owned());
        }
        drop(state);
        self.enter_after(folder, until)
    }

    /// The turn in `folder` for one who wants what the client there is still to be asked, and so
    /// lets it be asked first.
    pub(super) fn enter_after(self: &Arc<Self>, folder: &Path, until: Instant) -> Option<Turn> {
        let state = self.state.lock().expect("folders poisoned");
        let left = until.saturating_duration_since(Instant::now());
        let (mut state, _) = self
            .freed
            .wait_timeout_while(state, left, |state| {
                !state.stopping && state.taken.get(folder) == Some(&false)
            })
            .expect("folders poisoned");
        if state.stopping || state.taken.contains_key(folder) {
            return None;
        }
        state.taken.insert(folder.to_owned(), false);
        Some(Turn {
            folders: self.clone(),
            folder: folder.to_owned(),
            proved: false,
        })
    }

    /// Whether the client in `folder` has given its answer and waits to be asked one more thing.
    pub(super) fn lingers(&self, folder: &Path) -> bool {
        let state = self.state.lock().expect("folders poisoned");
        state.lingering.contains(folder)
    }

    fn linger(&self, folder: &Path) {
        let mut state = self.state.lock().expect("folders poisoned");
        state.lingering.insert(folder.to_owned());
    }

    /// Whether somebody waits for `folder` who cuts that last question short.
    pub(super) fn gives_way(&self, folder: &Path) -> bool {
        let state = self.state.lock().expect("folders poisoned");
        state.stopping || state.wanted.contains(folder)
    }

    /// The client in `folder` was given up. Who waits for its end hears so at once.
    fn leave_alone(&self, folder: &Path) {
        let mut state = self.state.lock().expect("folders poisoned");
        if let Some(alone) = state.taken.get_mut(folder) {
            *alone = true;
        }
        self.freed.notify_all();
    }

    fn hold(&self, folder: &Path) {
        let mut state = self.state.lock().expect("folders poisoned");
        state.held.insert(folder.to_owned());
        drop(state);
        self.leave_alone(folder);
    }

    /// Waits until no client is held in `folder`, or until `bound`. Whether one still is.
    pub(super) fn holds(&self, folder: &Path, bound: Duration) -> bool {
        let state = self.state.lock().expect("folders poisoned");
        let held = |state: &mut State| !state.stopping && state.held.contains(folder);
        let waited = self.freed.wait_timeout_while(state, bound, held);
        waited.expect("folders poisoned").0.held.contains(folder)
    }

    pub(super) fn stops(&self) -> bool {
        self.state.lock().expect("folders poisoned").stopping
    }

    /// The core is stopping: no client starts any more.
    pub(crate) fn begin_stop(&self) {
        self.state.lock().expect("folders poisoned").stopping = true;
        self.freed.notify_all();
    }

    /// Waits until every client has ended, up to `bound`.
    pub(crate) fn wait_idle(&self, bound: Duration) -> bool {
        let state = self.state.lock().expect("folders poisoned");
        let (state, _) = self
            .freed
            .wait_timeout_while(state, bound, |state| !state.taken.is_empty())
            .expect("folders poisoned");
        state.taken.is_empty()
    }
}

/// What a client left when it ended. No code: it was not told, or the output is not whole.
pub(super) struct Output {
    pub(super) code: Option<u32>,
    pub(super) bytes: Vec<u8>,
}

/// The part of an output with which a client that was to be asked more proved the sign-in.
/// Nothing the client says or does after it takes that back.
#[derive(Clone, Copy)]
pub(super) struct Proof {
    /// How much of the output that was.
    pub(super) length: usize,
    /// The time of the numbers in it.
    pub(super) given: i64,
}

pub(super) enum Run {
    /// The client has ended, or could not start. The turn goes on.
    Ended(Option<Output>, Option<Proof>, Turn),
    /// The client has answered, with numbers of that time if it is known. It runs on with its input
    /// open and keeps the folder until it ends.
    Held(Output, Option<i64>),
    /// Nobody waits any more. The client runs on and keeps the folder until it ends.
    GoesOn,
}

/// What the answer in the output leaves to do.
pub(super) enum After {
    /// No renewal can be under way any more, so the client may leave.
    Leaves,
    /// One can be. The time is that of the numbers, if it is known.
    CanRenew(Option<i64>),
    /// The service gave the numbers, of this time, to this very question: the sign-in is good, and
    /// the client may be asked one more thing before it leaves.
    Proved(i64),
}

/// Reads the output so far. `None`: another look can tell more, unless it is told that this is the
/// last one, or there is no answer yet.
pub(super) type Look = Box<dyn Fn(&[u8], bool) -> Option<After> + Send>;

/// What a client is given on its input.
pub(super) struct Input {
    /// The first line, written at its start.
    pub(super) frame: &'static [u8],
    /// Reads the answer to it.
    pub(super) look: Look,
    /// One more line for a client whose answer is `After::Proved`.
    pub(super) follow: Option<FollowUp>,
}

pub(super) struct FollowUp {
    pub(super) frame: &'static [u8],
    /// Whether the output holds the answer to `frame`.
    pub(super) answered: fn(&[u8]) -> bool,
    /// How long after the first answer the line is written.
    pub(super) after: Duration,
    /// How long its answer is waited for. After it the input is closed whatever came.
    pub(super) bound: Duration,
    /// Whether the caller gets the first answer at once, as `Run::Held`, and the rest only `late`.
    /// One whose deadline is near gets it at once either way.
    pub(super) early: bool,
}

/// Runs a client in the folder of `turn` and waits for it until `until`, or until the core stops.
/// What it says later goes to `late`, while the folder is still taken.
pub(super) fn run(
    platform: &Platform,
    spec: &LaunchSpec,
    input: Option<Input>,
    max_bytes: usize,
    turn: Turn,
    until: Instant,
    late: impl FnOnce((Output, Option<Proof>)) + Send + 'static,
) -> Run {
    let Ok(spec) = crate::clients::start::expand(platform, spec) else {
        return Run::Ended(None, None, turn);
    };
    // The turn can be older than a stop, which starts no client.
    if turn.folders.stops() {
        return Run::GoesOn;
    }
    let spec = spec.into_owned();
    let processes = platform.processes.clone();
    let trace = platform.trace.clone();
    let (folders, folder) = (turn.folders.clone(), turn.folder.clone());
    // Without a buffer: what nobody takes comes back to the thread.
    let (tx, rx) = mpsc::sync_channel(0);
    let started = thread::Builder::new()
        .name("ade-account-client".into())
        .spawn(move || {
            let held = |bytes, given| {
                turn.folders.hold(&turn.folder);
                let code = Some(0);
                let _ = tx.send(Run::Held(Output { code, bytes }, given));
            };
            let lingers = |bytes, more: &FollowUp, given| {
                turn.folders.linger(&turn.folder);
                // A caller whose deadline the second question would pass has the first
                // answer now, so it cannot lose what it was told in time.
                if more.early || Instant::now() + more.after + more.bound + LEAVES >= until {
                    let code = Some(0);
                    let _ = tx.send(Run::Held(Output { code, bytes }, Some(given)));
                }
            };
            let heard = Heeds {
                held,
                lingers,
                gives_way: || turn.folders.gives_way(&turn.folder),
                stops: || turn.folders.stops(),
                proved: turn.proved,
            };
            let mut proof = None;
            let output = to_its_end(
                &*processes,
                &trace,
                &spec,
                input,
                max_bytes,
                heard,
                &mut proof,
            );
            let ended = tx.send(Run::Ended(output, proof, turn));
            if let Err(mpsc::SendError(Run::Ended(output, proof, turn))) = ended {
                if let Some(output) = output {
                    late((output, proof));
                }
                drop(turn);
            }
        });
    if started.is_err() {
        return Run::GoesOn;
    }
    let told = loop {
        let left = until.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.min(STOP_LOOK)) {
            Err(mpsc::RecvTimeoutError::Timeout) if !left.is_zero() && !folders.stops() => {}
            told => break told,
        }
    };
    match told {
        Ok(run) => run,
        Err(cause) => {
            // Before the receiver goes: until then the thread cannot give the turn back.
            if cause == mpsc::RecvTimeoutError::Timeout {
                folders.leave_alone(&folder);
            }
            Run::GoesOn
        }
    }
}

/// What a running client tells the folders, and hears from them.
struct Heeds<H, L, G, S> {
    held: H,
    lingers: L,
    gives_way: G,
    stops: S,
    /// Whether a stop may cut it off.
    proved: bool,
}

fn to_its_end(
    processes: &dyn ProcessSupervisor,
    trace: &Trace,
    spec: &LaunchSpec,
    input: Option<Input>,
    max_bytes: usize,
    heeds: Heeds<
        impl Fn(Vec<u8>, Option<i64>),
        impl Fn(Vec<u8>, &FollowUp, i64),
        impl Fn() -> bool,
        impl Fn() -> bool,
    >,
    proof: &mut Option<Proof>,
) -> Option<Output> {
    let mut child = processes
        .spawn_piped(
            spec,
            PipedStdio {
                stdin: input.is_some(),
                stdout: true,
                stderr: false,
            },
        )
        .ok()?;
    // One small frame.
    let mut open = input.and_then(|input| Some((child.stdin.take()?, input)));
    let sent = open.as_mut().is_none_or(|(pipe, input)| {
        Write::write_all(pipe, input.frame)
            .and_then(|()| Write::flush(pipe))
            .is_ok()
    });
    let (heard, hears) = mpsc::channel();
    let (tx, rx) = mpsc::sync_channel(1);
    if let Some(output) = child.stdout.take() {
        let output = Heard(output, heard);
        thread::spawn(move || {
            let _ = tx.send(read_whole(output, max_bytes));
        });
    }
    let (mut told, begun, mut may_cut) = (false, Instant::now(), heeds.proved);
    let (mut said, mut answered, mut spoke) = (Vec::<u8>::new(), false, Instant::now());
    let mut closes = spoke + ENDLESS;
    // When the follow-up is due, and whether it has been written.
    let mut following = None::<(Instant, bool)>;
    let status = loop {
        // The closed input lets the client end by itself, also in the middle of a renewal. One that
        // has ended by itself a look after its answer is not held.
        if let Some((_, input)) = &open {
            let last = spoke.elapsed() >= SAVES || (heeds.stops)();
            match (!answered).then(|| (input.look)(&said, last)).flatten() {
                Some(After::CanRenew(given)) => {
                    (answered, closes) = (true, spoke + HOLD);
                    (heeds.held)(said.clone(), given);
                }
                Some(After::Proved(given)) if input.follow.is_some() && !(heeds.gives_way)() => {
                    answered = true;
                    if let Some(more) = &input.follow {
                        let due = Instant::now() + more.after;
                        (following, closes) = (Some((due, false)), due + more.bound);
                        let length = said.iter().rposition(|byte| *byte == b'\n');
                        let length = length.map_or(0, |end| end + 1);
                        *proof = Some(Proof { length, given });
                        (heeds.lingers)(said[..length].to_vec(), more, given);
                    }
                }
                None if said.len() <= max_bytes && Instant::now() < closes => {}
                _ => open = None,
            }
            for more in hears.try_iter() {
                said.extend(more);
                spoke = Instant::now();
            }
        }
        let mut done = false;
        if let (Some((pipe, input)), Some((due, written))) = (&mut open, &mut following)
            && let Some(more) = &input.follow
        {
            if (heeds.gives_way)() {
                done = true;
            } else if !*written && Instant::now() >= *due {
                *written = true;
                done = Write::write_all(pipe, more.frame)
                    .and_then(|()| Write::flush(pipe))
                    .is_err();
            } else if *written {
                done = (more.answered)(&said);
            }
        }
        if done {
            open = None;
        }
        if may_cut && (heeds.stops)() {
            may_cut = false;
            let _ = child.tree.stop(Signal::Terminate, STOP_GRACE);
        }
        let look = match may_cut {
            _ if open.is_some() => LOOK,
            true => STOP_LOOK,
            false => ENDLESS,
        };
        match child.tree.wait(look) {
            Ok(Some(status)) => break status,
            Ok(None) if !told && open.is_none() && begun.elapsed() >= ENDLESS => {
                told = true;
                let marker = "account.client_does_not_end";
                trace.emit("ade-core", None, Stage::Core(marker));
            }
            Ok(None) => {}
            // Only its end frees the folder, so the question is asked again.
            Err(_) => thread::sleep(Duration::from_secs(1)),
        }
    };
    let whole = rx.recv_timeout(OUTPUT_END).ok();
    // The client itself has ended. This is for what it left behind, which can hold the output.
    let _ = child.tree.stop(Signal::Terminate, STOP_GRACE);
    let (bytes, complete) = whole
        .or_else(|| {
            let (bytes, _) = rx.recv_timeout(OUTPUT_END).ok()?;
            Some((bytes, false))
        })
        .unwrap_or_default();
    let code = match status {
        ExitStatus::UnixCode { code } => Some(u32::from(code)),
        ExitStatus::WindowsCode { code } => Some(code),
        _ => None,
    };
    // A client that fails on the second question has still answered the first.
    let code = if proof.is_some() { Some(0) } else { code };
    Some(Output {
        code: code.filter(|_| sent && complete),
        bytes,
    })
}

/// An output whose bytes are also passed on while it is read.
struct Heard<R>(R, mpsc::Sender<Vec<u8>>);

impl<R: Read> Read for Heard<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let count = self.0.read(buffer)?;
        let _ = self.1.send(buffer[..count].to_vec());
        Ok(count)
    }
}

/// The output up to `max_bytes`, and whether that is all of it. The rest is read as well: a client
/// must not stand before a full pipe.
fn read_whole(mut output: impl Read, max_bytes: usize) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut complete = true;
    let mut buffer = [0; 8192];
    loop {
        match output.read(&mut buffer) {
            Ok(0) => return (kept, complete),
            Ok(count) => {
                let room = max_bytes - kept.len();
                complete &= count <= room;
                kept.extend_from_slice(&buffer[..count.min(room)]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return (kept, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use ade_platform::{Environment, PlatformConfig};

    use super::*;

    fn soon() -> Instant {
        Instant::now() + Duration::from_millis(50)
    }

    #[test]
    fn a_folder_has_one_client_at_a_time_and_a_stop_waits_for_it() {
        let folders = Arc::new(Folders::default());
        let (one, other) = (Path::new("/one"), Path::new("/other"));
        let turn = folders.enter(one, soon()).unwrap();
        assert!(folders.enter(one, soon()).is_none(), "two in one folder");
        assert!(folders.enter(other, soon()).is_some());

        // The next one starts as soon as the first has ended.
        let next = {
            let folders = folders.clone();
            thread::spawn(move || {
                let until = Instant::now() + Duration::from_secs(20);
                folders.enter(Path::new("/one"), until)
            })
        };
        drop(turn);
        let turn = next.join().unwrap().expect("the folder is free");

        // Nobody waits for this one any more, so nobody waits for its end either.
        folders.leave_alone(one);
        let asked = Instant::now();
        let long = asked + Duration::from_secs(20);
        assert!(folders.enter(one, long).is_none(), "two in one folder");
        assert!(asked.elapsed() < Duration::from_secs(10));

        folders.begin_stop();
        assert!(
            folders.enter(other, soon()).is_none(),
            "a start after the stop"
        );
        assert!(!folders.wait_idle(Duration::from_millis(50)));

        // A turn from before the stop starts nothing either. A start of this program would fail,
        // which is an end and not a client that goes on.
        let root = tempfile::tempdir().unwrap();
        let platform = ade_platform::native(PlatformConfig {
            root_override: Some(root.path().to_owned()),
            instance_suffix: Some("stopped".into()),
            ..PlatformConfig::default()
        })
        .unwrap();
        let spec = LaunchSpec {
            program: root.path().join("claude"),
            args: Vec::new(),
            cwd: root.path().to_owned(),
            env: Environment::new(),
            tag: "account.test".into(),
            sandbox: None,
        };
        let until = Instant::now() + Duration::from_secs(20);
        let after = run(&platform, &spec, None, 0, turn, until, |_| {});
        assert!(matches!(after, Run::GoesOn), "a client after the stop");
        assert!(folders.wait_idle(Duration::from_secs(20)));
    }

    #[test]
    fn a_long_output_is_read_to_its_end_and_kept_in_part() {
        let long = vec![b'a'; 20_000];
        let (kept, complete) = read_whole(&long[..], 10_000);
        assert_eq!((kept.len(), complete), (10_000, false));
        let (kept, complete) = read_whole(&long[..], 20_000);
        assert_eq!((kept.len(), complete), (20_000, true));
    }
}
