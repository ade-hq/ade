//! ADE-414: what happens to the string ADE writes as an agent hook command when a client hands it
//! to PowerShell or to Git Bash on Windows. Evidence only: the file asserts that every
//! observation was made, never what the observation shows.
//!
//! The target has no libtest harness (`harness = false` in Cargo.toml), for two reasons:
//! - the test binary doubles as the stub forwarder. A copy of it sits at a path with a space and
//!   at one without; started with `--ade-hook` as its first argument it records that it started,
//!   its arguments and its standard input, prints a marker on both output streams and exits 7;
//! - every observation line goes straight to the standard output handle. The Windows platform
//!   step runs without `--nocapture`, which would hide `println!` of passing libtest tests.
//!
//! A shell that is missing on the runner gives the observation `not_proven`, never a pass.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    proof::main();
}

#[cfg(windows)]
mod proof {
    use std::ffi::OsString;
    use std::fs::{self, OpenOptions};
    use std::io::{Read, Write};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use ade_platform::{hook_shell_command, quote_hook_argument};
    use serde_json::{Value, json};

    const LOG_NAME: &str = "hook-stub.log";
    const STUB_EXIT: i32 = 7;
    const PAYLOAD: &str = "{\"hook_event_name\":\"Stop\",\"session_id\":\"ade-414\"}\n";
    const TAIL: &str = "--ade-hook claude_hook Stop";
    const RUN_LIMIT: Duration = Duration::from_secs(20);
    const PROBE_LIMIT: Duration = Duration::from_secs(30);
    const BUDGET: Duration = Duration::from_secs(240);
    const STUB_STDIN_WAIT: Duration = Duration::from_secs(10);
    const TEXT_LIMIT: usize = 400;

    pub fn main() {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        if args.first().and_then(|first| first.to_str()) == Some("--ade-hook") {
            stub(&args);
        }
        prove();
    }

    // The stub forwarder.

    fn stub(args: &[OsString]) -> ! {
        let exe = std::env::current_exe().expect("the stub's own path");
        let log = exe.with_file_name(LOG_NAME);
        let names: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        append(&log, &json!({ "event": "start", "args": names }));
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut input = Vec::new();
            let result = std::io::stdin().lock().read_to_end(&mut input);
            let _ = sender.send((input, result.err().map(|error| error.to_string())));
        });
        match receiver.recv_timeout(STUB_STDIN_WAIT) {
            Ok((input, error)) => {
                let text = String::from_utf8_lossy(&input).into_owned();
                append(
                    &log,
                    &json!({ "event": "stdin", "bytes": input.len(), "text": text, "error": error }),
                );
            }
            Err(_) => append(&log, &json!({ "event": "stdin_timeout" })),
        }
        let _ = writeln!(std::io::stdout(), "STUB-STDOUT");
        let _ = writeln!(std::io::stderr(), "STUB-STDERR");
        std::process::exit(STUB_EXIT);
    }

    fn append(log: &Path, record: &Value) {
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log) {
            let _ = writeln!(file, "{record}");
        }
    }

    #[derive(Default)]
    struct StubRecord {
        starts: usize,
        args: Vec<String>,
        stdin_bytes: Option<u64>,
        stdin_timeout: bool,
    }

    fn read_log(log: &Path) -> StubRecord {
        let text = fs::read_to_string(log).unwrap_or_default();
        let mut record = StubRecord::default();
        for line in text.lines() {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            match value["event"].as_str() {
                Some("start") => {
                    record.starts += 1;
                    record.args = value["args"]
                        .as_array()
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(|item| item.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                }
                Some("stdin") => record.stdin_bytes = value["bytes"].as_u64(),
                Some("stdin_timeout") => record.stdin_timeout = true,
                _ => {}
            }
        }
        record
    }

    // Running a process with a bound.

    struct Outcome {
        spawn_error: Option<String>,
        timed_out: bool,
        code: Option<i32>,
        stdout: String,
        stderr: String,
    }

    fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<String> {
        let (sender, receiver) = mpsc::channel();
        if let Some(mut pipe) = pipe {
            thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                let _ = sender.send(String::from_utf8_lossy(&bytes).into_owned());
            });
        }
        receiver
    }

    fn run(mut command: Command, limit: Duration) -> Outcome {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                return Outcome {
                    spawn_error: Some(error.to_string()),
                    timed_out: false,
                    code: None,
                    stdout: String::new(),
                    stderr: String::new(),
                };
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            thread::spawn(move || {
                let _ = stdin.write_all(PAYLOAD.as_bytes());
            });
        }
        let stdout = drain(child.stdout.take());
        let stderr = drain(child.stderr.take());
        let deadline = Instant::now() + limit;
        let (code, timed_out) = loop {
            match child.try_wait() {
                Ok(Some(status)) => break (status.code(), false),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break (None, true);
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break (None, false);
                }
            }
        };
        let grace = Duration::from_secs(2);
        Outcome {
            spawn_error: None,
            timed_out,
            code,
            stdout: stdout.recv_timeout(grace).unwrap_or_default(),
            stderr: stderr.recv_timeout(grace).unwrap_or_default(),
        }
    }

    fn emit(line: &str) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }

    fn flat(text: &str) -> String {
        let joined = text
            .trim()
            .lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join(" | ");
        joined.chars().take(TEXT_LIMIT).collect()
    }

    fn first_line(text: &str) -> String {
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("unknown")
            .to_owned()
    }

    // The shells.

    #[derive(Clone, Copy)]
    enum Kind {
        PowerShell,
        GitBash {
            login: bool,
        },
        /// `ade_platform::hook_shell_command`, the `cmd.exe /D /S /C` ADE itself uses to run a
        /// configured hook command. A reference column, not a client.
        AdeCmd,
        /// What Codex runs on Windows when no shell is configured (codex-rs/hooks
        /// `command_runner.rs`, `build_command`): `%COMSPEC% /C "<command>"`, the command line in
        /// one more pair of quotes. This row runs that shape; it is not Codex.
        CodexCmd,
        /// `cmd.exe /c <command>` with the command line unwrapped, the shape Antigravity's pages
        /// name for hooks and the status line on Windows ("through `cmd.exe`", "`cmd /c`"). How the
        /// CLI quotes the string is not documented; this row is one guess, not the CLI.
        PlainCmd,
    }

    struct Shell {
        label: &'static str,
        kind: Kind,
        program: Option<PathBuf>,
        version: String,
    }

    impl Shell {
        fn new(label: &'static str, kind: Kind, program: Option<PathBuf>) -> Self {
            let mut shell = Shell {
                label,
                kind,
                program,
                version: "not found".to_owned(),
            };
            if shell.available() {
                let probe = match kind {
                    Kind::PowerShell => "$PSVersionTable.PSVersion.ToString()",
                    Kind::GitBash { .. } => "echo $BASH_VERSION",
                    Kind::AdeCmd | Kind::CodexCmd | Kind::PlainCmd => "ver",
                };
                shell.version = shell.command(probe).map_or_else(
                    || "unknown".to_owned(),
                    |command| first_line(&run(command, PROBE_LIMIT).stdout),
                );
            }
            shell
        }

        fn available(&self) -> bool {
            matches!(self.kind, Kind::AdeCmd | Kind::CodexCmd | Kind::PlainCmd)
                || self.program.is_some()
        }

        /// How a client passes the string: as the one argument after `-Command` for PowerShell
        /// and after `-c` for bash, quoted by the standard library the way Node's `spawn` does.
        fn command(&self, text: &str) -> Option<Command> {
            match self.kind {
                Kind::AdeCmd => Some(hook_shell_command(OsString::from(text))),
                Kind::PlainCmd => {
                    let comspec = env_dir("COMSPEC").unwrap_or_else(|| PathBuf::from("cmd.exe"));
                    let mut command = Command::new(comspec);
                    command.arg("/c").raw_arg(text);
                    Some(command)
                }
                Kind::CodexCmd => {
                    let comspec = env_dir("COMSPEC").unwrap_or_else(|| PathBuf::from("cmd.exe"));
                    let mut command = Command::new(comspec);
                    command.arg("/C").raw_arg(format!("\"{text}\""));
                    Some(command)
                }
                Kind::PowerShell => {
                    let mut command = Command::new(self.program.as_ref()?);
                    command
                        .args(["-NoProfile", "-NonInteractive", "-Command"])
                        .arg(text);
                    Some(command)
                }
                Kind::GitBash { login } => {
                    let mut command = Command::new(self.program.as_ref()?);
                    if login {
                        command.arg("-l");
                    }
                    command.arg("-c").arg(text);
                    Some(command)
                }
            }
        }
    }

    fn env_dir(name: &str) -> Option<PathBuf> {
        std::env::var_os(name).map(PathBuf::from)
    }

    fn find_on_path(name: &str) -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
    }

    fn windows_powershell() -> Option<PathBuf> {
        env_dir("SystemRoot")
            .map(|root| {
                root.join("System32")
                    .join("WindowsPowerShell")
                    .join("v1.0")
                    .join("powershell.exe")
            })
            .filter(|path| path.is_file())
            .or_else(|| find_on_path("powershell.exe"))
    }

    /// Git for Windows' own `bash.exe`. `bash.exe` on PATH can be the WSL launcher in System32,
    /// which is not Git Bash, so PATH is not searched for it.
    fn git_bash() -> Option<PathBuf> {
        let mut candidates = Vec::new();
        for (variable, below) in [
            ("ProgramFiles", ""),
            ("ProgramW6432", ""),
            ("ProgramFiles(x86)", ""),
            ("LOCALAPPDATA", "Programs"),
        ] {
            if let Some(base) = env_dir(variable) {
                let git = base.join(below).join("Git");
                candidates.push(git.join("bin").join("bash.exe"));
                candidates.push(git.join("usr").join("bin").join("bash.exe"));
            }
        }
        if let Some(root) = find_on_path("git.exe")
            .as_deref()
            .and_then(Path::parent)
            .and_then(Path::parent)
        {
            candidates.push(root.join("bin").join("bash.exe"));
        }
        candidates.into_iter().find(|candidate| candidate.is_file())
    }

    fn shells() -> Vec<Shell> {
        vec![
            Shell::new("powershell.exe", Kind::PowerShell, windows_powershell()),
            Shell::new("pwsh.exe", Kind::PowerShell, find_on_path("pwsh.exe")),
            Shell::new("git-bash -c", Kind::GitBash { login: false }, git_bash()),
            Shell::new("git-bash -l -c", Kind::GitBash { login: true }, git_bash()),
            Shell::new("cmd.exe via hook_shell_command", Kind::AdeCmd, None),
            Shell::new("cmd.exe /C quoted (Codex shape)", Kind::CodexCmd, None),
            Shell::new("cmd.exe /c plain (Antigravity shape)", Kind::PlainCmd, None),
        ]
    }

    // The stubs and the strings.

    struct Stub {
        label: &'static str,
        path: PathBuf,
        log: PathBuf,
    }

    fn make_stub(root: &Path, label: &'static str, directory: &str) -> Stub {
        let dir = root.join(directory);
        fs::create_dir_all(&dir).expect("create the stub directory");
        let path = dir.join("ade-hook.exe");
        fs::copy(std::env::current_exe().expect("the test binary"), &path)
            .expect("copy the test binary as the stub");
        Stub {
            label,
            log: dir.join(LOG_NAME),
            path,
        }
    }

    /// The strings tried for one stub: ADE's own (`current`), the candidates for a fix, and the
    /// Codex shape with its leading `exec`. The unquoted ones need a path without a space.
    fn candidates(stub: &Stub) -> Vec<(&'static str, String)> {
        let back = stub.path.to_string_lossy().into_owned();
        let forward = back.replace('\\', "/");
        let quoted_back = quote_hook_argument(&back);
        let quoted_forward = quote_hook_argument(&forward);
        let mut list = vec![
            ("current", format!("{quoted_back} {TAIL}")),
            ("amp", format!("& {quoted_back} {TAIL}")),
            ("quoted_fwd", format!("{quoted_forward} {TAIL}")),
            ("amp_fwd", format!("& {quoted_forward} {TAIL}")),
            (
                "codex_exec",
                format!("exec {quoted_back} --ade-hook codex_hook Stop"),
            ),
        ];
        if !back.contains(' ') {
            list.push(("unquoted", format!("{back} {TAIL}")));
            list.push(("unquoted_fwd", format!("{forward} {TAIL}")));
        }
        list
    }

    // Observations.

    struct Observation {
        started: Option<bool>,
        summary: String,
    }

    /// One planned observation: a string, handed to one shell, for one stub.
    struct Cell<'a> {
        shell: &'a str,
        version: &'a str,
        stub: &'a Stub,
        candidate: &'a str,
        text: &'a str,
    }

    fn execute(
        cell: &Cell<'_>,
        command: Option<Command>,
        unavailable: Option<&str>,
        deadline: Instant,
    ) -> Observation {
        let Cell {
            shell,
            version,
            stub,
            candidate,
            text,
        } = *cell;
        let _ = fs::remove_file(&stub.log);
        let stub_label = stub.label;
        let command_text = format!("{text:?}");
        let remaining = deadline.saturating_duration_since(Instant::now());
        let skipped = if let Some(reason) = unavailable {
            Some(reason.to_owned())
        } else if remaining.is_zero() {
            Some("the time budget of the run was used".to_owned())
        } else if command.is_none() {
            Some("no program to start".to_owned())
        } else {
            None
        };
        let command = match (skipped, command) {
            (None, Some(command)) => command,
            (skipped, _) => {
                let reason = skipped.unwrap_or_default();
                emit(&format!(
                    "ADE-414 OBS shell={shell:?} version={version:?} stub={stub_label} candidate={candidate} status=not_proven reason={reason:?} command={command_text}"
                ));
                return Observation {
                    started: None,
                    summary: "not_proven".to_owned(),
                };
            }
        };
        let outcome = run(command, RUN_LIMIT.min(remaining));
        if let Some(error) = outcome.spawn_error {
            emit(&format!(
                "ADE-414 OBS shell={shell:?} version={version:?} stub={stub_label} candidate={candidate} status=not_proven reason={:?} command={command_text}",
                format!("the shell did not start: {error}")
            ));
            return Observation {
                started: None,
                summary: "not_proven".to_owned(),
            };
        }
        let record = read_log(&stub.log);
        let started = record.starts > 0;
        let starts = record.starts;
        let args = format!("{:?}", record.args);
        let stdin_bytes = match (record.stdin_bytes, record.stdin_timeout) {
            (Some(bytes), _) => bytes.to_string(),
            (None, true) => "never_closed".to_owned(),
            (None, false) => "not_recorded".to_owned(),
        };
        let stdin_arrived = record.stdin_bytes.is_some_and(|bytes| bytes > 0);
        let expected = PAYLOAD.len();
        let exit = outcome
            .code
            .map_or_else(|| "none".to_owned(), |code| code.to_string());
        let timed_out = outcome.timed_out;
        let stdout = flat(&outcome.stdout);
        let stderr = flat(&outcome.stderr);
        emit(&format!(
            "ADE-414 OBS shell={shell:?} version={version:?} stub={stub_label} candidate={candidate} status=observed started={started} starts={starts} args={args} stdin_arrived={stdin_arrived} stdin_bytes={stdin_bytes} stdin_expected={expected} exit={exit} timed_out={timed_out} stdout={stdout:?} stderr={stderr:?} command={command_text}"
        ));
        Observation {
            started: Some(started),
            summary: format!(
                "{}(exit={exit})",
                if started { "started" } else { "not_started" }
            ),
        }
    }

    struct Cleanup(PathBuf);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub fn prove() {
        let started_at = Instant::now();
        let deadline = started_at + BUDGET;
        let root = std::env::temp_dir().join(format!("ade-414-hook-proof-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let _cleanup = Cleanup(root.clone());
        let stubs = [
            make_stub(&root, "spaced", "dir with space"),
            make_stub(&root, "plain", "nospace"),
        ];
        emit(&format!(
            "ADE-414 ENV root={root:?} payload_bytes={} run_limit_s={} stub_exit={STUB_EXIT}",
            PAYLOAD.len(),
            RUN_LIMIT.as_secs()
        ));

        // The control: the stub started directly must start, or no shell row means anything.
        let mut controls = Vec::new();
        for stub in &stubs {
            let mut command = Command::new(&stub.path);
            command.args(["--ade-hook", "claude_hook", "Stop"]);
            let text = format!("{:?} {TAIL}", stub.path);
            let cell = Cell {
                shell: "direct (no shell)",
                version: "n/a",
                stub,
                candidate: "control",
                text: &text,
            };
            let observation = execute(&cell, Some(command), None, deadline);
            controls.push((stub.label, observation.started));
        }

        let shells = shells();
        let mut observations = Vec::new();
        for shell in &shells {
            for stub in &stubs {
                let mut parts = Vec::new();
                for (name, text) in candidates(stub) {
                    let unavailable =
                        (!shell.available()).then_some("shell not found on this runner");
                    let cell = Cell {
                        shell: shell.label,
                        version: &shell.version,
                        stub,
                        candidate: name,
                        text: &text,
                    };
                    let observation = execute(&cell, shell.command(&text), unavailable, deadline);
                    parts.push(format!("{name}={}", observation.summary));
                    observations.push(observation);
                }
                let label = shell.label;
                let stub_label = stub.label;
                let line = parts.join(" ");
                emit(&format!(
                    "ADE-414 SUMMARY shell={label:?} stub={stub_label} {line}"
                ));
            }
        }

        let planned: usize = shells.len()
            * stubs
                .iter()
                .map(|stub| candidates(stub).len())
                .sum::<usize>();
        let seconds = started_at.elapsed().as_secs();
        let made = observations.len();
        let proven = observations
            .iter()
            .filter(|observation| observation.started.is_some())
            .count();
        emit(&format!(
            "ADE-414 DONE planned={planned} made={made} observed={proven} not_proven={} seconds={seconds}",
            made - proven
        ));

        for (label, started) in controls {
            assert_eq!(
                started,
                Some(true),
                "the stub did not start when run directly ({label} path), so no shell observation proves anything"
            );
        }
        assert_eq!(made, planned, "every planned observation must be made");
    }
}
