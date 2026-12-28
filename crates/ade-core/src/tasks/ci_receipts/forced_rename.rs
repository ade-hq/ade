//! Windows-only carrier instrumentation for the direct-close regression.
use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use super::{Target, poll_git, refresh_checks};
use crate::{supervisor::Service, wire::tasks::TaskWaitForChecks};

const BOUND: Duration = Duration::from_secs(20);

struct Gate {
    ready: SyncSender<()>,
    release: Receiver<()>,
}

thread_local! {
    static READER: RefCell<Option<Gate>> = const { RefCell::new(None) };
    static RELEASE: RefCell<Option<SyncSender<()>>> = const { RefCell::new(None) };
}

/// Even a deliberate rename failure must let the real Git child exit.
pub(in crate::tasks) struct ForcedRead {
    release: SyncSender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for ForcedRead {
    fn drop(&mut self) {
        RELEASE.take();
        let _ = self.release.try_send(());
        let result = self.thread.take().expect("forced CI read thread").join();
        if !thread::panicking() {
            result.expect("the forced CI read completed");
        }
    }
}

pub(in crate::tasks) fn start(service: Arc<Service>, project: &str, head: &str) -> ForcedRead {
    let target = Target::new(project, head, TaskWaitForChecks::Merge);
    let (ready, admitted) = sync_channel(1);
    let (finish, release) = sync_channel(1);
    let thread = thread::spawn(move || {
        READER.set(Some(Gate { ready, release }));
        // The next Git call will be refused once the direct close commits.
        let _ = refresh_checks(
            &service,
            &target,
            true,
            None,
            Some(poll_git::Reason::OpenTask),
        );
        assert!(READER.take().is_none(), "the CI read must reach Git");
    });
    let read = ForcedRead {
        release: finish.clone(),
        thread: Some(thread),
    };
    admitted
        .recv_timeout(BOUND)
        .expect("Git must hold the project folder before the close");
    RELEASE.set(Some(finish));
    read
}

pub(super) fn hold_child(cwd: &Path, head: &str) {
    let Some(gate) = READER.take() else {
        return;
    };
    // Keep a native Git child in this working directory for the lifetime of the admission.
    let mut child = Command::new("git")
        .args(["cat-file", "--batch-check"])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn the native Git holder");
    let mut input = child.stdin.take().expect("Git stdin");
    writeln!(input, "HEAD").expect("query the active Git child");
    let mut output = BufReader::new(child.stdout.take().expect("Git stdout"));
    let mut answer = String::new();
    output
        .read_line(&mut answer)
        .expect("read the Git handshake");
    assert!(answer.contains(" commit "), "Git handshake: {answer}");
    let pid = child.id();
    eprintln!("ADE-1015 FORCE entered head={head} pid={pid}");
    let _ = gate.ready.send(());
    let released = gate.release.recv_timeout(BOUND);
    drop(input);
    assert!(child.wait().expect("reap the native Git holder").success());
    released.expect("release the native Git holder");
    eprintln!("ADE-1015 FORCE child exited head={head} pid={pid}");
}

pub(super) fn release_on_wait(head: &str, ended: bool) {
    if let Some(release) = RELEASE.take() {
        assert!(!ended, "the matching Git must still be in flight");
        eprintln!("ADE-1015 FORCE waiting head={head}");
        release
            .send(())
            .expect("release Git from ClosingRead::wait");
    }
}
