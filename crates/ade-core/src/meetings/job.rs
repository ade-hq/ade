use std::{
    future::Future,
    io::{self, Read, Write},
};

use tokio::{sync::watch, time::Instant};

use super::Failure;

const CHUNK: usize = 128 * 1024;

#[derive(Clone)]
pub(super) struct Job {
    signal: watch::Receiver<bool>,
    deadline: Instant,
}

impl Job {
    pub(super) fn new(signal: watch::Receiver<bool>, deadline: Instant) -> Self {
        Self { signal, deadline }
    }

    pub(super) fn check(&self) -> Result<(), Failure> {
        if *self.signal.borrow() {
            Err(Failure::Cancelled)
        } else if Instant::now() >= self.deadline {
            Err(Failure::Timeout)
        } else {
            Ok(())
        }
    }

    pub(super) fn check_io(&self) -> io::Result<()> {
        // ErrorKind::Interrupted would make readers retry a cancelled operation.
        self.check()
            .map_err(|_| io::Error::other("meeting import stopped"))
    }

    pub(super) fn io<T>(&self, inner: T) -> CheckedIo<'_, T> {
        CheckedIo { job: self, inner }
    }

    /// Run an async operation that can be dropped. Blocking workers are awaited separately.
    pub(super) async fn while_active<T>(
        &self,
        operation: impl Future<Output = Result<T, Failure>>,
    ) -> Result<T, Failure> {
        let mut signal = self.signal.clone();
        tokio::select! {
            biased;
            _ = signal.wait_for(|cancelled| *cancelled) => Err(Failure::Cancelled),
            _ = tokio::time::sleep_until(self.deadline) => Err(Failure::Timeout),
            result = operation => result,
        }
    }
}

pub(super) struct CheckedIo<'a, T> {
    job: &'a Job,
    inner: T,
}

impl<T: Read> Read for CheckedIo<'_, T> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.job.check_io()?;
        let count = buffer.len().min(CHUNK);
        self.inner.read(&mut buffer[..count])
    }
}

impl<T: Write> Write for CheckedIo<'_, T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.job.check_io()?;
        self.inner.write(&bytes[..bytes.len().min(CHUNK)])
    }

    fn flush(&mut self) -> io::Result<()> {
        self.job.check_io()?;
        self.inner.flush()
    }
}
