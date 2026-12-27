use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use tokio::sync::{Notify, oneshot};

pub(crate) struct Gate {
    pub(crate) role: String,
    pub(crate) bound: Duration,
    pub(crate) stop_waiting: Notify,
    before_commit: Mutex<Option<(oneshot::Sender<()>, mpsc::Receiver<bool>)>>,
}

impl Gate {
    pub(crate) fn new(
        role: String,
        bound: Duration,
    ) -> (Arc<Self>, oneshot::Receiver<()>, mpsc::Sender<bool>) {
        let (written, reply_written) = oneshot::channel();
        let (release, decision) = mpsc::channel();
        let gate = Self {
            role,
            bound,
            stop_waiting: Notify::new(),
            before_commit: Mutex::new(Some((written, decision))),
        };
        (Arc::new(gate), reply_written, release)
    }

    // The connection runs this callback on the blocking pool after a successful write.
    pub(super) fn record(&self) -> bool {
        let gate = self.before_commit.lock().unwrap().take();
        gate.is_none_or(|(written, decision)| {
            written.send(()).is_ok() && decision.recv() == Ok(true)
        })
    }
}
