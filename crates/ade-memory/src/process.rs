//! Running a program once, with a bound and without a terminal.

use std::{
    ffi::OsString,
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::config::EnvMap;

#[derive(Debug)]
pub enum RunError {
    Spawn(io::Error),
    Failed { code: Option<i32> },
    TimedOut,
}

/// Run `program` with exactly `env` as its environment and no terminal: stdin is closed and stdout
/// and stderr are pipes, so `isatty` is false for all three. The output is drained and dropped.
/// A run that outlives `bound` is killed.
pub fn run_bounded(
    program: &Path,
    args: &[OsString],
    env: &EnvMap,
    bound: Duration,
) -> Result<(), RunError> {
    let mut command = Command::new(program);
    let mut child = ade_platform::without_console(&mut command)
        .args(args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(RunError::Spawn)?;
    let pipes: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|pipe| Box::new(pipe) as _),
        child.stderr.take().map(|pipe| Box::new(pipe) as _),
    ];
    let drains: Vec<_> = pipes
        .into_iter()
        .flatten()
        .map(|mut pipe| thread::spawn(move || io::copy(&mut pipe, &mut io::sink())))
        .collect();
    let deadline = Instant::now() + bound;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RunError::TimedOut);
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(error) => return Err(RunError::Spawn(error)),
        }
    };
    for drain in drains {
        let _ = drain.join();
    }
    if status.success() {
        Ok(())
    } else {
        Err(RunError::Failed {
            code: status.code(),
        })
    }
}
