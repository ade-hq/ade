use std::{
    path::Path,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use super::Target;
use crate::{
    git::{GitOutput, git},
    store::{ProjectRecord, Store},
    supervisor::Service,
    wire::common::Error,
};

const CLOSE_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub(super) enum Reason {
    OpenTask,
    ExplicitWait,
}

pub(super) struct Read<'a> {
    pub(super) service: &'a Service,
    pub(super) store: &'a Mutex<Store>,
    pub(super) target: &'a Target,
    pub(super) project: &'a ProjectRecord,
    pub(super) reason: Reason,
}

impl Read<'_> {
    pub(super) fn eligible(&self, store: &Store) -> bool {
        match self.reason {
            Reason::OpenTask => store
                .ci_head_is_open(&self.target.project, &self.target.head)
                .unwrap_or(false),
            Reason::ExplicitWait => self
                .service
                .ci_receipts
                .waits
                .lock()
                .expect("CI waits poisoned")
                .targets
                .contains_key(self.target),
        }
    }

    pub(super) fn run(&self, cwd: &Path, args: &[&str]) -> Result<GitOutput, Error> {
        #[cfg(all(test, windows))]
        let mut probe = crate::tasks::windows_rename_probe::PollRead::enter(
            cwd,
            &self.target.head,
            match self.reason {
                Reason::OpenTask => "open task",
                Reason::ExplicitWait => "explicit wait",
            },
            args,
        );
        let interrupted = || Error {
            code: "interrupted".into(),
            message: "The CI poll target changed".into(),
            retryable: true,
            admitted: false,
            details: Default::default(),
        };
        let paths = self.service.platform.paths.as_ref();
        if !paths
            .file_id(cwd)
            .is_ok_and(|id| id == self.project.file_id)
            || !paths
                .file_id(self.project.common_dir.as_path())
                .is_ok_and(|id| id == self.project.common_dir_file_id)
        {
            return Err(interrupted());
        }
        let store = self.store.lock().expect("store poisoned");
        let current = store
            .project(&self.target.project)
            .map_err(|_| interrupted())?
            .ok_or_else(interrupted)?;
        if current.removed_at.is_some()
            || current.path != self.project.path
            || current.canonical_path != self.project.canonical_path
            || current.common_dir != self.project.common_dir
            || current.file_id != self.project.file_id
            || current.common_dir_file_id != self.project.common_dir_file_id
            || !self.eligible(&store)
        {
            return Err(interrupted());
        }
        // Admission and closing a task are serialized by the store. Only this single command is
        // in flight when the mutex is released, and the next command must be admitted afresh.
        let _command = self.service.ci_receipts.poll_git.start(self.target);
        drop(store);
        #[cfg(all(test, windows))]
        if let Some(probe) = &mut probe {
            probe.admitted();
        }
        git(&self.service.git, cwd, args)
    }
}

#[derive(Default)]
pub(super) struct InFlight(Mutex<Option<Arc<Command>>>);

struct Command {
    target: Target,
    ended: Mutex<bool>,
    changed: Condvar,
}

impl InFlight {
    fn start(&self, target: &Target) -> Running<'_> {
        let command = Arc::new(Command {
            target: target.clone(),
            ended: Mutex::new(false),
            changed: Condvar::new(),
        });
        // Reader::reads serializes these commands even between different targets.
        *self.0.lock().expect("CI Git command poisoned") = Some(command.clone());
        Running {
            active: self,
            command,
        }
    }

    pub(super) fn closing(&self, matches: impl FnOnce(&str, &str) -> bool) -> Option<ClosingRead> {
        let command = self.0.lock().expect("CI Git command poisoned").clone();
        command
            .filter(|command| matches(&command.target.project, &command.target.head))
            .map(|command| ClosingRead {
                command,
                deadline: Instant::now() + CLOSE_WAIT,
            })
    }
}

pub(crate) struct ClosingRead {
    command: Arc<Command>,
    deadline: Instant,
}

impl ClosingRead {
    pub(crate) fn wait(self) {
        let ended = self
            .command
            .ended
            .lock()
            .expect("CI Git completion poisoned");
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        drop(
            self.command
                .changed
                .wait_timeout_while(ended, remaining, |ended| !*ended)
                .expect("CI Git completion poisoned"),
        );
    }
}

struct Running<'a> {
    active: &'a InFlight,
    command: Arc<Command>,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        *self.active.0.lock().expect("CI Git command poisoned") = None;
        *self
            .command
            .ended
            .lock()
            .expect("CI Git completion poisoned") = true;
        self.command.changed.notify_all();
    }
}
