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
use crate::wire::accounts::AccountClient;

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
    /// Those whose client was asked something and has given no answer yet.
    unanswered: HashSet<PathBuf>,
    /// Folders for whose client somebody waits who cannot use that last answer.
    wanted: HashSet<PathBuf>,
    /// Those whose client was only introduced, has answered and ends after `HOLD`.
    introduced: HashSet<PathBuf>,
    /// The folders with a second client beside an introduced one, and whether nobody waits for that
    /// one any more.
    beside: HashMap<PathBuf, bool>,
    stopping: bool,
}

impl State {
    /// Whether a client runs in `folder` for whose end or answer somebody still waits.
    fn waited_for(&self, folder: &Path) -> bool {
        [&self.taken, &self.beside]
            .iter()
            .any(|clients| clients.get(folder) == Some(&false))
    }

    fn is_empty(&self) -> bool {
        self.taken.is_empty() && self.beside.is_empty()
    }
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
    /// An introduced client is there, and keeps the folder when this value ends.
    beside: bool,
    /// A stop of the core cuts the client of this turn off.
    cut: bool,
}

impl Turn {
    /// The same turn for a client that renews nothing, so that a stop of the core cuts it off
    /// (accounts.md 1.5, rule 6).
    pub(super) fn cut_at_stop(mut self) -> Self {
        self.cut = true;
        self
    }

    /// Whether an introduced client is in the folder already.
    pub(super) fn beside(&self) -> bool {
        self.beside
    }

    /// Whether the client beside which this turn was given is still there. True for any other turn.
    pub(super) fn kept(&self) -> bool {
        let state = self.folders.state.lock().expect("folders poisoned");
        !self.beside || state.introduced.contains(&self.folder)
    }

    /// Whether the client that starts in this turn is asked something whose answer is stored whenever
    /// it comes.
    fn asks(&self, question: bool) {
        let mut state = self.folders.state.lock().expect("folders poisoned");
        if question {
            state.unanswered.insert(self.folder.clone());
        } else {
            state.unanswered.remove(&self.folder);
        }
    }

    /// The client of this turn is held: nobody waits for its answer any more, and only a move waits
    /// for its end.
    fn hold(&self) {
        if self.beside {
            self.folders.hold_beside(&self.folder);
        } else {
            self.folders.hold(&self.folder);
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut state = self.folders.state.lock().expect("folders poisoned");
        if self.beside {
            state.beside.remove(&self.folder);
        } else {
            state.taken.remove(&self.folder);
            state.introduced.remove(&self.folder);
        }
        // These tell of the one of the two that was asked something, and that one ends first.
        if !state.beside.contains_key(&self.folder) {
            state.held.remove(&self.folder);
            state.lingering.remove(&self.folder);
            state.unanswered.remove(&self.folder);
            state.wanted.remove(&self.folder);
        }
        self.folders.freed.notify_all();
    }
}

impl Folders {
    /// The turn in `folder`, once no other client of the core runs there. `None` when one still
    /// does at `until`, when one was left alone there, or when the core is stopping. A client that
    /// only waits to be asked one more thing gives way at once. Beside one that was only introduced
    /// the turn is given: that one saves the renewal which it can be in, and the next client asks for
    /// none (accounts.md 1.5, rule 11).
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
                !state.stopping && state.waited_for(folder)
            })
            .expect("folders poisoned");
        let beside = state.introduced.contains(folder);
        if state.stopping
            || state.taken.contains_key(folder) && !beside
            || state.beside.contains_key(folder)
        {
            return None;
        }
        if beside {
            state.beside.insert(folder.to_owned(), false);
            // It has not waited for the introduced one, so it must not give way to itself.
            state.wanted.remove(folder);
        } else {
            state.taken.insert(folder.to_owned(), false);
        }
        Some(Turn {
            folders: self.clone(),
            folder: folder.to_owned(),
            beside,
            cut: false,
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
        state.unanswered.remove(folder);
        self.freed.notify_all();
    }

    /// Whether somebody waits for `folder` who cuts that last question short.
    pub(super) fn gives_way(&self, folder: &Path) -> bool {
        let state = self.state.lock().expect("folders poisoned");
        state.stopping || state.wanted.contains(folder)
    }

    /// The client in `folder` was given up. Who waits for its end hears so at once.
    fn leave_alone(&self, folder: &Path) {
        self.give_up(folder, |state| &mut state.taken);
    }

    /// The same of one that runs beside an introduced client.
    fn leave_beside_alone(&self, folder: &Path) {
        self.give_up(folder, |state| &mut state.beside);
    }

    fn give_up(&self, folder: &Path, of: impl Fn(&mut State) -> &mut HashMap<PathBuf, bool>) {
        let mut state = self.state.lock().expect("folders poisoned");
        if let Some(alone) = of(&mut state).get_mut(folder) {
            *alone = true;
        }
        self.freed.notify_all();
    }

    fn hold(&self, folder: &Path) {
        let mut state = self.state.lock().expect("folders poisoned");
        state.held.insert(folder.to_owned());
        state.unanswered.remove(folder);
        drop(state);
        self.leave_alone(folder);
    }

    /// The same of one that runs beside an introduced client.
    fn hold_beside(&self, folder: &Path) {
        let mut state = self.state.lock().expect("folders poisoned");
        state.held.insert(folder.to_owned());
        state.unanswered.remove(folder);
        drop(state);
        self.leave_beside_alone(folder);
    }

    /// The client in `folder` was introduced, and stays for a renewal that it can be in.
    fn introduce(&self, folder: &Path) {
        let mut state = self.state.lock().expect("folders poisoned");
        state.introduced.insert(folder.to_owned());
        drop(state);
        self.leave_alone(folder);
    }

    /// The introduced client in `folder` may leave, unless another one runs beside it. From then on
    /// nobody enters beside it, and who wants the folder waits for its end.
    fn departs(&self, folder: &Path) -> bool {
        let mut state = self.state.lock().expect("folders poisoned");
        if state.beside.contains_key(folder) {
            return false;
        }
        if state.introduced.remove(folder) {
            state.taken.insert(folder.to_owned(), false);
        }
        true
    }

    /// Waits until no client is held in `folder`, or until `bound`. Whether one still is. One that
    /// was only introduced does not count.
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

    /// The client for whose end a stop of the core still waits. Only Claude Code runs here: its
    /// sign-in is lost when it is cut off in a renewal. `None`: nothing is waited for.
    pub(crate) fn still_running(&self) -> Option<AccountClient> {
        let state = self.state.lock().expect("folders poisoned");
        (!state.taken.is_empty()).then_some(AccountClient::ClaudeCode)
    }

    /// Whether a client was asked something and has given no answer yet, whoever waits for it.
    pub(crate) fn awaits_answer(&self) -> bool {
        let state = self.state.lock().expect("folders poisoned");
        !state.unanswered.is_empty()
    }

    /// Waits until each of those has answered or ended, up to `until`. What an ended one said is
    /// stored then. `false`: one still owes its answer.
    pub(crate) fn wait_answers(&self, until: Instant) -> bool {
        let state = self.state.lock().expect("folders poisoned");
        let left = until.saturating_duration_since(Instant::now());
        let owed = |state: &mut State| !state.unanswered.is_empty();
        let waited = self.freed.wait_timeout_while(state, left, owed);
        waited.expect("folders poisoned").0.unanswered.is_empty()
    }

    /// Waits until every client has ended, up to `bound`.
    pub(crate) fn wait_idle(&self, bound: Duration) -> bool {
        let state = self.state.lock().expect("folders poisoned");
        let (state, _) = self
            .freed
            .wait_timeout_while(state, bound, |state| !state.is_empty())
            .expect("folders poisoned");
        state.is_empty()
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
    /// The client is only introduced: once it has answered, others may run beside it.
    pub(super) introduces: bool,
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
    let introduces = input.as_ref().is_some_and(|input| input.introduces);
    turn.asks(input.is_some() && !introduces);
    let (folders, folder, beside) = (turn.folders.clone(), turn.folder.clone(), turn.beside);
    // Without a buffer: what nobody takes comes back to the thread.
    let (tx, rx) = mpsc::sync_channel(0);
    let started = thread::Builder::new()
        .name("ade-account-client".into())
        .spawn(move || {
            let held = |bytes, given| {
                if introduces {
                    turn.folders.introduce(&turn.folder);
                } else {
                    turn.hold();
                }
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
                departs: || !introduces || turn.folders.departs(&turn.folder),
                stops: || turn.folders.stops(),
                cut: turn.cut,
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
                if beside {
                    folders.leave_beside_alone(&folder);
                } else {
                    folders.leave_alone(&folder);
                }
            }
            Run::GoesOn
        }
    }
}

/// What a running client tells the folders, and hears from them.
struct Heeds<H, L, G, D, S> {
    held: H,
    lingers: L,
    gives_way: G,
    departs: D,
    stops: S,
    /// Whether a stop cuts it off.
    cut: bool,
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
    let (mut told, begun, mut may_cut) = (false, Instant::now(), heeds.cut);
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
                // A stop lets an introduced client go, which ends its renewal first by itself.
                None if said.len() <= max_bytes
                    && (Instant::now() < closes
                        && !(input.introduces && answered && (heeds.stops)())
                        || answered && !(heeds.departs)()) => {}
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
        assert_eq!(folders.still_running(), Some(AccountClient::ClaudeCode));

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
        assert_eq!(folders.still_running(), None);
    }

    #[test]
    fn a_turn_stands_beside_a_client_that_is_only_introduced_and_beside_no_other() {
        let folders = Arc::new(Folders::default());
        let one = Path::new("/one");
        let turn = folders.enter(one, soon()).unwrap();
        assert!(!turn.beside);
        assert!(folders.enter(one, soon()).is_none(), "it has not answered");
        folders.hold(one);
        assert!(folders.enter(one, soon()).is_none(), "beside a question");
        drop(turn);

        let turn = folders.enter(one, soon()).unwrap();
        folders.introduce(one);
        // Nobody waits for its end, and its answer says nothing of the sign-in.
        assert!(!folders.holds(one, Duration::ZERO));
        let status = folders.enter(one, soon()).expect("a turn beside it");
        assert!(status.beside);
        assert!(folders.enter(one, soon()).is_none(), "two at once");
        drop(status);
        let status = folders.enter(one, soon()).expect("the next one");

        // The introduced one ends first: the folder is free only when the other has ended too.
        drop(turn);
        assert!(folders.enter(one, soon()).is_none(), "beside the status");
        assert!(!folders.wait_idle(Duration::from_millis(50)));
        drop(status);
        assert!(folders.wait_idle(Duration::ZERO));
        let turn = folders.enter(one, soon()).expect("the folder is free");
        assert!(!turn.beside);

        // It leaves when nobody runs beside it, and an answer given beside it counts only while it
        // is there.
        folders.introduce(one);
        let status = folders.enter(one, soon()).unwrap();
        assert!(status.beside && status.kept());
        assert!(!folders.departs(one), "one runs beside it");
        drop(status);
        assert!(folders.departs(one));
        assert!(folders.enter(one, soon()).is_none(), "it is leaving");
        folders.introduce(one);
        let status = folders.enter(one, soon()).unwrap();
        drop(turn);
        assert!(!status.kept(), "it has left before the answer");
        drop(status);
        let turn = folders.enter(one, soon()).unwrap();
        assert!(turn.kept());

        // One that was given up beside it is waited for by nobody.
        folders.introduce(one);
        let status = folders.enter(one, soon()).unwrap();
        folders.leave_beside_alone(one);
        let asked = Instant::now();
        let long = asked + Duration::from_secs(20);
        assert!(folders.enter(one, long).is_none());
        assert!(asked.elapsed() < Duration::from_secs(10));
        drop(status);
        folders.begin_stop();
        assert!(folders.enter(one, soon()).is_none());
    }

    #[test]
    fn a_question_that_is_held_beside_an_introduced_client_holds_up_a_move_alone() {
        let folders = Arc::new(Folders::default());
        let one = Path::new("/one");
        let introduced = folders.enter(one, soon()).unwrap();
        folders.introduce(one);
        let question = folders.enter(one, soon()).expect("a turn beside it");
        assert!(!folders.gives_way(one), "it gives way to itself");
        folders.linger(one);
        question.hold();

        // Nobody waits for its answer any more, so nobody is kept for that long.
        let asked = Instant::now();
        let long = asked + Duration::from_secs(20);
        assert!(folders.enter(one, long).is_none(), "a third client");
        assert!(asked.elapsed() < Duration::from_secs(10));
        // A move waits for its end, and that is the end of the question and not of the other one.
        assert!(folders.holds(one, Duration::ZERO));
        drop(question);
        assert!(!folders.holds(one, Duration::ZERO));
        assert!(!folders.lingers(one));
        let next = folders.enter(one, soon()).expect("the next one beside it");
        assert!(next.beside() && next.kept() && !folders.gives_way(one));
        drop((next, introduced));
        assert!(folders.wait_idle(Duration::ZERO));
    }

    #[test]
    fn a_stop_waits_for_a_question_without_an_answer_and_for_no_other_client() {
        let folders = Arc::new(Folders::default());
        let one = Path::new("/one");
        let turn = folders.enter(one, soon()).unwrap();
        assert!(!folders.awaits_answer(), "it was asked nothing");
        turn.asks(true);
        // Nobody waits for the answer any more, and it is still owed.
        folders.leave_alone(one);
        assert!(!folders.wait_answers(soon()), "it is thrown away");
        assert!(folders.awaits_answer());
        turn.hold();
        assert!(!folders.awaits_answer(), "it has answered and is held");
        drop(turn);

        let turn = folders.enter(one, soon()).unwrap();
        turn.asks(true);
        folders.linger(one);
        assert!(!folders.awaits_answer(), "it has answered and lingers");
        turn.asks(true);
        turn.asks(false);
        assert!(!folders.awaits_answer(), "a status in the same turn");

        folders.introduce(one);
        assert!(!folders.awaits_answer(), "it is only introduced");
        let question = folders.enter(one, soon()).expect("a turn beside it");
        question.asks(true);
        assert!(folders.awaits_answer(), "a question beside it");
        question.hold();
        assert!(!folders.awaits_answer(), "that one is held");
        drop(question);

        // The end of a client ends the wait too.
        let question = folders.enter(one, soon()).expect("the next one beside it");
        question.asks(true);
        let ends = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            drop(question);
        });
        let asked = Instant::now();
        assert!(folders.wait_answers(asked + Duration::from_secs(20)));
        assert!(asked.elapsed() < Duration::from_secs(10));
        assert!(!folders.awaits_answer());
        ends.join().unwrap();
        drop(turn);
        assert!(folders.wait_idle(Duration::ZERO));
    }

    #[test]
    fn who_comes_during_an_introduction_goes_beside_that_client() {
        let folders = Arc::new(Folders::default());
        let one = Path::new("/one");
        let turn = folders.enter(one, soon()).unwrap();
        let next = {
            let folders = folders.clone();
            thread::spawn(move || {
                let until = Instant::now() + Duration::from_secs(20);
                folders.enter(Path::new("/one"), until)
            })
        };
        assert!(folders.enter(one, soon()).is_none(), "it has not answered");
        folders.introduce(one);
        let next = next.join().unwrap().expect("a turn beside it");
        assert!(next.beside() && next.kept(), "a second client of its own");
        drop(next);
        drop(turn);
        assert!(folders.wait_idle(Duration::ZERO));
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
