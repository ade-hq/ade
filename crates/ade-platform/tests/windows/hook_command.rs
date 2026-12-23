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
//!
//! ADE-423 adds the second part, the `ADE-423` lines: how the status line's command starts, one
//! case for each of its ways in the order the selector uses: (1) the path with forward slashes
//! and no quotes, (2) the 8.3 short path (a long folder name with a space; the line `SHORTPATH`
//! prints what `GetShortPathNameW` gave, and the row is `not_proven` when the volume keeps no
//! short names), (3) the bare name `ade-hook.exe` through a PATH built the way `cli_environment`
//! builds it (`<data>/bin` first). Ways 1 and 2 run in Windows PowerShell 5.1, PowerShell 7 and
//! Git Bash with `-l`; way 3 runs in every mode (no profile, the profile files of the runner, a
//! fixture profile that edits PATH, Git Bash with and without `-l`), each with a matched control
//! that has no `bin` on PATH. Every row starts from an empty working directory, and a bare-name
//! row first prints what the shell resolves for the name after its startup. The negative control
//! must complete with the lookup finding nothing; a row that timed out, was interrupted, or had a
//! profile that did not run is `not_proven` and does not count as observed. The launcher in
//! `<data>/bin` is made by `ade_platform::link_executable`, the function `install_link` calls,
//! which is a staged copy and a rename on Windows; `launcher_made_without_administrator_rights`
//! is `proven` only for a token without elevation, both copies made and both launchers started
//! directly.
//!
//! ADE-426 adds the `ADE-426` lines: the string ADE writes as Codex's `commandWindows`
//! (`windows_shell_hook_command`), run as Codex runs it, in both PowerShells with the lines Codex
//! adds after it and through `cmd /C`. A row that ran without the right arguments, standard
//! input and exit code fails the run, but for a path with a space in `cmd`, which that string is
//! not made for.
//!
//! ADE-425 adds the `ADE-425` lines: a command line through `hook_shell_command`, with a path that
//! has a space and with quotes of its own around the whole line. A row that did not start the stub
//! once, with the right arguments, standard input and exit code, fails the run.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    proof::main();
}

#[cfg(windows)]
mod proof {
    use std::ffi::{OsStr, OsString};
    use std::fs::{self, OpenOptions};
    use std::io::{Read, Write};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use ade_platform::{
        hook_shell_command, link_executable, quote_hook_argument, short_path,
        windows_shell_hook_command,
    };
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
        /// ADE-426: Codex's own PowerShell call, with the lines it adds to give the exit code of
        /// the hook back (codex-rs/hooks `command_runner.rs`, `build_command`, 0.179.0).
        CodexPowerShell,
        /// ADE-423: PowerShell as a client may start it with the user's profile files: the same
        /// call without `-NoProfile`. Whether the runner has any profile file is printed.
        PowerShellProfile,
        /// ADE-423: `-NoProfile`, then a fixture profile dot-sourced in front of the string. The
        /// fixture edits PATH the way tool installers do, so the row shows whether a profile that
        /// edits PATH hides the launcher.
        PowerShellFixture,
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
        /// The fixture profile of `Kind::PowerShellFixture`.
        profile: Option<PathBuf>,
        /// What a row has to say about the shell besides its label (ADE-423): for the profile
        /// files of the runner, whether it has any.
        note: String,
    }

    impl Shell {
        fn new(
            label: &'static str,
            kind: Kind,
            program: Option<PathBuf>,
            deadline: Instant,
        ) -> Self {
            let mut shell = Shell {
                label,
                kind,
                program,
                version: "not found".to_owned(),
                profile: None,
                note: String::new(),
            };
            shell.detect_version(deadline);
            shell
        }

        /// The version line of the shell. A PowerShell is asked with `-NoProfile`, so that a
        /// profile's output cannot become the version.
        fn detect_version(&mut self, deadline: Instant) {
            if !self.available() {
                return;
            }
            let command = match self.kind {
                Kind::PowerShell
                | Kind::CodexPowerShell
                | Kind::PowerShellProfile
                | Kind::PowerShellFixture => self.program.as_ref().map(|program| {
                    let mut command = Command::new(program);
                    command
                        .args(["-NoProfile", "-NonInteractive", "-Command"])
                        .arg("$PSVersionTable.PSVersion.ToString()");
                    command
                }),
                Kind::GitBash { .. } => self.command("echo $BASH_VERSION"),
                Kind::AdeCmd | Kind::CodexCmd | Kind::PlainCmd => self.command("ver"),
            };
            self.version = command.map_or_else(
                || "unknown".to_owned(),
                |command| {
                    let limit = PROBE_LIMIT.min(deadline.saturating_duration_since(Instant::now()));
                    first_line(&run(command, limit).stdout)
                },
            );
        }

        fn with_profile(mut self, profile: PathBuf) -> Self {
            self.profile = Some(profile);
            self
        }

        /// `command` with the PATH of the child set to `path`, when one is given.
        fn command_with_path(&self, text: &str, path: Option<&OsStr>) -> Option<Command> {
            let mut command = self.command(text)?;
            if let Some(path) = path {
                command.env("PATH", path);
            }
            Some(command)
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
                Kind::CodexPowerShell => {
                    let mut command = Command::new(self.program.as_ref()?);
                    command.args(["-NoProfile", "-Command"]).arg(format!(
                        "{text}\nif ($?) {{ exit 0 }}\nif ($LASTEXITCODE) {{ exit $LASTEXITCODE }}\nexit 1"
                    ));
                    Some(command)
                }
                Kind::PowerShellProfile => {
                    let mut command = Command::new(self.program.as_ref()?);
                    command.args(["-NonInteractive", "-Command"]).arg(text);
                    Some(command)
                }
                Kind::PowerShellFixture => {
                    let mut command = Command::new(self.program.as_ref()?);
                    let profile = self.profile.as_ref()?.to_string_lossy().into_owned();
                    command
                        .args(["-NoProfile", "-NonInteractive", "-Command"])
                        .arg(format!(". '{profile}'; {text}"));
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

    fn shells(deadline: Instant) -> Vec<Shell> {
        vec![
            Shell::new(
                "powershell.exe",
                Kind::PowerShell,
                windows_powershell(),
                deadline,
            ),
            Shell::new(
                "pwsh.exe",
                Kind::PowerShell,
                find_on_path("pwsh.exe"),
                deadline,
            ),
            Shell::new(
                "git-bash -c",
                Kind::GitBash { login: false },
                git_bash(),
                deadline,
            ),
            Shell::new(
                "git-bash -l -c",
                Kind::GitBash { login: true },
                git_bash(),
                deadline,
            ),
            Shell::new(
                "cmd.exe via hook_shell_command",
                Kind::AdeCmd,
                None,
                deadline,
            ),
            Shell::new(
                "cmd.exe /C quoted (Codex shape)",
                Kind::CodexCmd,
                None,
                deadline,
            ),
            Shell::new(
                "cmd.exe /c plain (Antigravity shape)",
                Kind::PlainCmd,
                None,
                deadline,
            ),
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
        /// The marker that starts the observation line: `ADE-414` or `ADE-423`.
        tag: &'a str,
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
            tag,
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
                    "{tag} OBS shell={shell:?} version={version:?} stub={stub_label} candidate={candidate} status=not_proven reason={reason:?} command={command_text}"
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
                "{tag} OBS shell={shell:?} version={version:?} stub={stub_label} candidate={candidate} status=not_proven reason={:?} command={command_text}",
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
            "{tag} OBS shell={shell:?} version={version:?} stub={stub_label} candidate={candidate} status=observed started={started} starts={starts} args={args} stdin_arrived={stdin_arrived} stdin_bytes={stdin_bytes} stdin_expected={expected} exit={exit} timed_out={timed_out} stdout={stdout:?} stderr={stderr:?} command={command_text}"
        ));
        Observation {
            started: Some(started),
            summary: format!(
                "{}(exit={exit})",
                if started { "started" } else { "not_started" }
            ),
        }
    }

    // ADE-423: the status line, one case for each of its ways (adapters.md 4.1).
    //
    // The order is the selector's: (1) the path with forward slashes and no quotes, (2) the
    // 8.3 short path, (3) the bare name `ade-hook.exe` through a PATH with `<data>/bin` first,
    // (4) the owner's line (nothing to start). Each way is started from an EMPTY working directory
    // in PowerShell 5.1 and 7 and in Git Bash with `-l`; the bare name also in every other mode
    // (profile files of the runner, a fixture profile that edits PATH, Git Bash without `-l`), each
    // with a matched control that has no `bin` on PATH. After startup the shell prints what it
    // resolves for the bare name (`Get-Command`, `type -P`), so another `ade-hook.exe` is seen.

    const LAUNCHER: &str = "ade-hook.exe";
    const STATUS_TAIL: &str = "--ade-hook claude_statusline";
    const MARK: &str = "ADE-423";
    const STATUS_BUDGET: Duration = Duration::from_secs(420);
    const FIXTURE_MARKER: &str = "ade-423-fixture";

    /// Whether this process's token is elevated, as an administrator's is when UAC is off or when
    /// it was started elevated. `None` when the token cannot be read.
    fn token_elevated() -> Option<bool> {
        use std::ffi::c_void;
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::Security::{
            GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: the pseudo handle of this process and an output handle that is closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned = 0u32;
        // SAFETY: the buffer is a TOKEN_ELEVATION and its size is the size passed.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                (&mut elevation as *mut TOKEN_ELEVATION).cast::<c_void>(),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned,
            )
        };
        // SAFETY: the token handle was opened above and is closed once.
        unsafe { CloseHandle(token) };
        (ok != 0).then_some(elevation.TokenIsElevated != 0)
    }

    /// What a real symbolic link to the test binary does for this token, as information only:
    /// ADE does not use one on Windows (`link_executable` copies).
    fn symlink_attempt(root: &Path) -> String {
        let core = std::env::current_exe().expect("the test binary");
        let link = root.join("symlink-attempt.exe");
        match std::os::windows::fs::symlink_file(&core, &link) {
            Ok(()) => {
                let _ = fs::remove_file(&link);
                "created".to_owned()
            }
            Err(error) => format!("refused os_error={:?}", error.raw_os_error()),
        }
    }

    /// `<root>/<directory>/bin/ade-hook.exe`, made by the function ADE makes its launchers with.
    /// Returns the stub and whether the copy was made.
    fn make_launcher(root: &Path, label: &'static str, directory: &str) -> (Stub, bool) {
        let bin = root.join(directory).join("bin");
        let link = bin.join(LAUNCHER);
        let core = std::env::current_exe().expect("the test binary");
        let created = fs::create_dir_all(&bin).and_then(|()| link_executable(&core, &link));
        let result = match &created {
            Ok(()) => "ok".to_owned(),
            Err(error) => format!("failed os_error={:?} {error}", error.raw_os_error()),
        };
        let exists = link.is_file();
        let is_symlink =
            fs::symlink_metadata(&link).is_ok_and(|meta| meta.file_type().is_symlink());
        emit(&format!(
            "{MARK} LINK bin={label} path={link:?} made_by=ade_platform::link_executable result={result:?} exists={exists} is_symlink={is_symlink}"
        ));
        let stub = Stub {
            label,
            log: bin.join(LOG_NAME),
            path: link,
        };
        (stub, created.is_ok() && exists)
    }

    /// A profile that edits PATH the way tool installers do: appends a directory, then puts
    /// another in front. It also leaves a marker the row checks before it runs the bare name.
    fn fixture_profile(root: &Path) -> PathBuf {
        let path = root.join("fixture-profile.ps1");
        let text = format!(
            "$env:Path = \"$env:Path;C:\\ade-423-fixture-appended\"\r\n\
             $env:Path = \"C:\\ade-423-fixture-prepended;$env:Path\"\r\n\
             $env:ADE_423_PROFILE = '{FIXTURE_MARKER}'\r\n"
        );
        fs::write(&path, text).expect("write the fixture profile");
        path
    }

    /// What the probe for the profile files of a PowerShell found.
    #[derive(Debug, PartialEq)]
    enum Profiles {
        /// At least one profile file exists.
        Found,
        /// The probe finished and every file it looks for is absent.
        Absent,
        /// The probe timed out, failed to start, did not finish cleanly or its output was cut:
        /// nothing is known about the profile files.
        NotProven(String),
    }

    /// The profile files a PowerShell looks for, and whether each exists on this runner. The
    /// whole output is judged first; only what is printed is shortened afterwards.
    fn profile_files(program: &Path, deadline: Instant) -> (Profiles, String) {
        let script = "@($PROFILE.AllUsersAllHosts, $PROFILE.AllUsersCurrentHost, \
                      $PROFILE.CurrentUserAllHosts, $PROFILE.CurrentUserCurrentHost) | \
                      ForEach-Object { $_ + ' exists=' + (Test-Path -LiteralPath $_) }";
        let mut command = Command::new(program);
        command
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(script);
        let outcome = run(command, PROBE_LIMIT.min(remaining(deadline)));
        let shown = flat(&outcome.stdout);
        let state = if let Some(error) = &outcome.spawn_error {
            Profiles::NotProven(format!("the probe did not start: {error}"))
        } else if outcome.timed_out || outcome.code != Some(0) {
            Profiles::NotProven(format!(
                "the probe did not finish cleanly (timed_out={}, exit={:?})",
                outcome.timed_out, outcome.code
            ))
        } else {
            let found = outcome
                .stdout
                .lines()
                .filter(|line| line.trim_end().ends_with("exists=True"))
                .count();
            let absent = outcome
                .stdout
                .lines()
                .filter(|line| line.trim_end().ends_with("exists=False"))
                .count();
            match (found, absent) {
                (found, _) if found > 0 => Profiles::Found,
                (0, 4) => Profiles::Absent,
                _ => Profiles::NotProven(format!(
                    "the probe printed {absent} absent and {found} found lines of the four it asks for"
                )),
            }
        };
        (state, shown)
    }

    fn bare_name_shells(profile: &Path, deadline: Instant) -> Vec<Shell> {
        let labels = [
            [
                "powershell.exe -NoProfile",
                "powershell.exe with the profile files of the runner",
                "powershell.exe with a fixture profile that edits PATH",
            ],
            [
                "pwsh.exe -NoProfile",
                "pwsh.exe with the profile files of the runner",
                "pwsh.exe with a fixture profile that edits PATH",
            ],
        ];
        let programs = [
            ("powershell.exe", windows_powershell()),
            ("pwsh.exe", find_on_path("pwsh.exe")),
        ];
        let bash = git_bash();
        let mut shells = Vec::new();
        for ((name, program), labels) in programs.into_iter().zip(labels) {
            let mut profile_note = "no PowerShell program on this runner".to_owned();
            match &program {
                Some(program) => {
                    let (state, files) = profile_files(program, deadline);
                    emit(&format!(
                        "{MARK} PROFILE shell={name:?} program={program:?} state={state:?} files={files:?}"
                    ));
                    profile_note = match state {
                        Profiles::Found => "profile_files_found".to_owned(),
                        Profiles::Absent => {
                            "profile loading is on and no runner profile file exists (confirmed)"
                                .to_owned()
                        }
                        Profiles::NotProven(reason) => {
                            format!("profile probe not_proven: {reason}")
                        }
                    };
                }
                None => emit(&format!(
                    "{MARK} PROFILE shell={name:?} program=none files=\"not found\""
                )),
            }
            shells.push(Shell::new(
                labels[0],
                Kind::PowerShell,
                program.clone(),
                deadline,
            ));
            let mut with_files = Shell::new(
                labels[1],
                Kind::PowerShellProfile,
                program.clone(),
                deadline,
            );
            with_files.note = profile_note;
            shells.push(with_files);
            shells.push(
                Shell::new(labels[2], Kind::PowerShellFixture, program, deadline)
                    .with_profile(profile.to_owned()),
            );
        }
        shells.push(Shell::new(
            "git-bash -c",
            Kind::GitBash { login: false },
            bash.clone(),
            deadline,
        ));
        shells.push(Shell::new(
            "git-bash -l -c",
            Kind::GitBash { login: true },
            bash,
            deadline,
        ));
        shells
    }

    fn remaining(deadline: Instant) -> Duration {
        deadline.saturating_duration_since(Instant::now())
    }

    /// The text a shell is given for one row: first what it resolves for the bare name once its
    /// startup is done, then the status line command itself. A fixture profile row first checks
    /// that the profile ran and edited PATH, and stops when it did not.
    fn row_text(kind: Kind, command: &str) -> String {
        match kind {
            Kind::GitBash { .. } => format!(
                "r=$(type -P {LAUNCHER}) && {{ c=$(cygpath -w \"$r\" 2>/dev/null || echo \"$r\"); \
                 printf 'RESOLVED=%s\\n' \"$c\"; }} || printf 'RESOLVED=none\\n'; {command}"
            ),
            _ => {
                let resolve = format!(
                    "$c = @(Get-Command -Name '{LAUNCHER}' -CommandType Application \
                     -ErrorAction SilentlyContinue)[0]; \
                     if ($c) {{ Write-Output ('RESOLVED=' + $c.Source) }} \
                     else {{ Write-Output 'RESOLVED=none' }}; {command}"
                );
                if matches!(kind, Kind::PowerShellFixture) {
                    format!(
                        "if ($env:ADE_423_PROFILE -ne '{FIXTURE_MARKER}' \
                         -or $env:Path -notlike '*C:\\ade-423-fixture-prepended*' \
                         -or $env:Path -notlike '*C:\\ade-423-fixture-appended*') \
                         {{ Write-Output 'FIXTURE=not_applied'; exit 3 }}; \
                         Write-Output 'FIXTURE=applied'; {resolve}"
                    )
                } else {
                    resolve
                }
            }
        }
    }

    /// `text` as a comparable path: slashes forward, a Git Bash drive prefix (`/c/`) as `c:/`,
    /// letter case ignored.
    fn comparable(text: &str) -> String {
        let text = text.trim().replace('\\', "/");
        let bytes = text.as_bytes();
        let text = if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b'/'
        {
            format!("{}:{}", bytes[1] as char, &text[2..])
        } else {
            text
        };
        text.to_lowercase()
    }

    /// Whether the shell resolved the name to the file `stub`: the same file when both exist,
    /// else the same text.
    fn same_file(resolved: &str, stub: &Path) -> bool {
        let found = PathBuf::from(comparable(resolved));
        match (fs::canonicalize(&found), fs::canonicalize(stub)) {
            (Ok(a), Ok(b)) => a == b,
            _ => comparable(resolved) == comparable(&stub.to_string_lossy()),
        }
    }

    /// What the row is expected to show.
    #[derive(Clone, Copy, PartialEq)]
    enum Expect {
        /// The status line command starts the stub. The bare name rows also say what the shell
        /// resolved; a result other than the intended file is an observation, not a failure.
        Start { resolves: bool },
        /// The negative control: the lookup completes and finds nothing, and nothing starts.
        NotFound,
    }

    /// What one row came to: the verdict, the short result word, the text for the SUMMARY lines,
    /// and for a row that proved nothing, why.
    struct Seen {
        verdict: Verdict,
        result: String,
        summary: String,
        reason: String,
    }

    impl Seen {
        fn not_proven(reason: &str) -> Self {
            Seen {
                verdict: Verdict::NotProven,
                result: "not_proven".to_owned(),
                summary: "not_proven".to_owned(),
                reason: reason.to_owned(),
            }
        }
    }

    #[derive(Debug, PartialEq)]
    enum Verdict {
        /// The row completed and shows what its summary says.
        Observed,
        /// The row could not show anything: the shell is missing, did not start, timed out, was
        /// interrupted, did not report its lookup, or a profile did not run.
        NotProven,
        /// A control that does not hold: a launch or a lookup that must not have happened.
        Failed,
    }

    struct Row<'a> {
        case: &'a str,
        /// The shell's label, version and note, and whether it is a fixture profile row.
        label: &'a str,
        version: &'a str,
        note: &'a str,
        fixture: bool,
        stub: &'a Stub,
        mode: &'a str,
        command_text: &'a str,
    }

    impl<'a> Row<'a> {
        fn new(
            case: &'a str,
            shell: &'a Shell,
            stub: &'a Stub,
            mode: &'a str,
            command_text: &'a str,
        ) -> Self {
            Row {
                case,
                label: shell.label,
                version: &shell.version,
                note: &shell.note,
                fixture: matches!(shell.kind, Kind::PowerShellFixture),
                stub,
                mode,
                command_text,
            }
        }

        /// A launcher started directly, with no shell.
        fn direct(stub: &'a Stub, command_text: &'a str) -> Self {
            Row {
                case: "control",
                label: "direct (no shell)",
                version: "n/a",
                note: "",
                fixture: false,
                stub,
                mode: "direct",
                command_text,
            }
        }
    }

    /// What the rows add up to.
    #[derive(Default)]
    struct Tally {
        planned: usize,
        observed: usize,
        not_proven: usize,
        failed: Vec<String>,
    }

    impl Tally {
        fn add(&mut self, verdict: &Verdict, what: String) {
            self.planned += 1;
            match verdict {
                Verdict::Observed => self.observed += 1,
                Verdict::NotProven => self.not_proven += 1,
                Verdict::Failed => {
                    self.observed += 1;
                    self.failed.push(what);
                }
            }
        }
    }

    fn marker_value(text: &str, key: &str) -> Option<String> {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(key))
            .map(|value| value.trim().to_owned())
    }

    /// One row: the command is started from the empty directory, bounded by the shared deadline,
    /// and its line is printed. Only a row that completed and, for a bare name, reported its
    /// lookup can be `Observed`.
    fn observe(
        row: &Row<'_>,
        command: Option<Command>,
        empty: &Path,
        expect: Expect,
        deadline: Instant,
    ) -> Seen {
        let Row {
            case,
            label,
            version,
            note,
            fixture,
            stub,
            mode,
            command_text,
        } = *row;
        let _ = fs::remove_file(&stub.log);
        let stub_label = stub.label;
        let line = |status: &str, detail: &str| {
            format!(
                "{MARK} OBS case={case} shell={label:?} version={version:?} stub={stub_label} mode={mode} shell_note={note:?} status={status} {detail} command={command_text:?}"
            )
        };
        let left = remaining(deadline);
        let Some(mut command) = command else {
            let text = line("not_proven", "reason=\"shell not found on this runner\"");
            emit(&text);
            return Seen::not_proven("shell not found on this runner");
        };
        if left.is_zero() {
            let text = line(
                "not_proven",
                "reason=\"the time budget of the run was used\"",
            );
            emit(&text);
            return Seen::not_proven("the time budget of the run was used");
        }
        command.current_dir(empty);
        let outcome = run(command, RUN_LIMIT.min(left));
        if let Some(error) = outcome.spawn_error {
            let text = line(
                "not_proven",
                &format!("reason={:?}", format!("the shell did not start: {error}")),
            );
            emit(&text);
            return Seen::not_proven(&format!("the shell did not start: {error}"));
        }
        let record = read_log(&stub.log);
        let starts = record.starts;
        let exit = outcome
            .code
            .map_or_else(|| "none".to_owned(), |code| code.to_string());
        let stdout = flat(&outcome.stdout);
        let stderr = flat(&outcome.stderr);
        let detail = format!(
            "starts={starts} args={:?} exit={exit} timed_out={} stdout={stdout:?} stderr={stderr:?}",
            record.args, outcome.timed_out
        );
        // A shell that timed out or was killed before it finished says nothing.
        if outcome.timed_out || outcome.code.is_none() {
            let reason = if outcome.timed_out {
                "the shell timed out before the row finished"
            } else {
                "the shell was interrupted before the row finished"
            };
            emit(&line("not_proven", &format!("reason={reason:?} {detail}")));
            return Seen::not_proven(reason);
        }
        // A fixture profile row needs its profile to have run and edited PATH.
        if fixture && marker_value(&outcome.stdout, "FIXTURE=").as_deref() != Some("applied") {
            emit(&line(
                "not_proven",
                &format!("reason=\"the fixture profile was refused or did not run\" {detail}"),
            ));
            return Seen::not_proven("the fixture profile was refused or did not run");
        }
        let resolves = matches!(expect, Expect::Start { resolves: true } | Expect::NotFound);
        let resolved = marker_value(&outcome.stdout, "RESOLVED=");
        if resolves && resolved.is_none() {
            emit(&line(
                "not_proven",
                &format!("reason=\"the shell did not report its lookup\" {detail}"),
            ));
            return Seen::not_proven("the shell did not report its lookup");
        }
        let found = resolved.as_deref().filter(|value| *value != "none");
        let detail = format!(
            "resolved={:?} {detail}",
            resolved.as_deref().unwrap_or("n/a")
        );
        let started = starts > 0;
        let (verdict, summary) = match expect {
            Expect::NotFound => match (found, started) {
                (None, false) => (Verdict::Observed, "not_found"),
                (Some(_), _) => (Verdict::Failed, "control_found_a_program"),
                (None, true) => (Verdict::Failed, "control_started"),
            },
            Expect::Start { resolves: false } => (
                Verdict::Observed,
                if started { "started" } else { "not_started" },
            ),
            Expect::Start { resolves: true } => match found {
                Some(path) if same_file(path, &stub.path) => (
                    Verdict::Observed,
                    if started {
                        "started"
                    } else {
                        "resolved_but_not_started"
                    },
                ),
                Some(_) => (Verdict::Observed, "resolved_elsewhere"),
                None => (Verdict::Observed, "not_found"),
            },
        };
        emit(&line(
            if verdict == Verdict::Failed {
                "failed"
            } else {
                "observed"
            },
            &format!("result={summary} {detail}"),
        ));
        Seen {
            verdict,
            result: summary.to_owned(),
            summary: format!("{summary}(exit={exit})"),
            reason: String::new(),
        }
    }

    /// A row kept for the PROOF lines.
    struct Rec {
        way: u8,
        shell: String,
        mode: String,
        stub: String,
        verdict: Verdict,
        result: String,
        reason: String,
    }

    impl Rec {
        fn of(way: u8, shell: &str, mode: &str, stub: &str, seen: &Seen) -> Self {
            Rec {
                way,
                shell: shell.to_owned(),
                mode: mode.to_owned(),
                stub: stub.to_owned(),
                verdict: match seen.verdict {
                    Verdict::Observed => Verdict::Observed,
                    Verdict::NotProven => Verdict::NotProven,
                    Verdict::Failed => Verdict::Failed,
                },
                result: seen.result.clone(),
                reason: seen.reason.clone(),
            }
        }
    }

    /// The shells of the PROOF lines.
    const PROOF_SHELLS: [&str; 3] = [
        "powershell.exe -NoProfile",
        "pwsh.exe -NoProfile",
        "git-bash -l -c",
    ];

    /// What the rows of one way in one shell prove: `proven`, `not_started` (every row finished and
    /// some start did not happen), or `not_proven` (a row could not finish, or a control did not
    /// hold). Way 3 is proven only when each row with the bin folder started the intended copy
    /// and its matched row without the folder finished and found nothing.
    fn proof(recs: &[Rec], way: u8, shell: &str) -> (&'static str, String) {
        let rows: Vec<&Rec> = recs
            .iter()
            .filter(|rec| rec.way == way && rec.shell == shell)
            .collect();
        if rows.is_empty() {
            return ("not_proven", "no row was made".to_owned());
        }
        if let Some(row) = rows.iter().find(|row| row.verdict != Verdict::Observed) {
            let why = if row.verdict == Verdict::Failed {
                format!(
                    "a control did not hold: {} {} {}",
                    row.mode, row.stub, row.result
                )
            } else {
                row.reason.clone()
            };
            return ("not_proven", why);
        }
        let holds = |row: &Rec| {
            if way == 3 && row.mode == "bin_not_on_path" {
                row.result == "not_found"
            } else {
                row.result == "started"
            }
        };
        if rows.iter().all(|row| holds(row)) {
            let text = match way {
                1 => "the plain forward-slash path started the stub",
                2 => "the short path started the stub",
                _ => {
                    "the bare name started the intended copy with the bin folder and found nothing without it"
                }
            };
            ("proven", text.to_owned())
        } else {
            let bad: Vec<String> = rows
                .iter()
                .filter(|row| !holds(row))
                .map(|row| format!("{} {}={}", row.mode, row.stub, row.result))
                .collect();
            ("not_started", bad.join(", "))
        }
    }

    /// The second part of the run. The PATH of a child is built as `cli_environment` builds it:
    /// the bin directory first, then the PATH the test process has. Returns what failed, so that
    /// the caller reports it after every line is printed.
    fn prove_status_line(root: &Path, deadline: Instant) -> Vec<String> {
        let started_at = Instant::now();
        let empty = root.join("empty-working-directory");
        fs::create_dir_all(&empty).expect("create the empty working directory");
        let elevated = token_elevated();
        let symlink = symlink_attempt(root);
        let (spaced, spaced_made) = make_launcher(root, "spaced", "dir with space");
        let (plain_bin, plain_made) = make_launcher(root, "plain", "nospace");
        let bins = [spaced, plain_bin];
        let base = std::env::var_os("PATH").unwrap_or_default();
        let path_for = |stub: &Stub| -> OsString {
            let bin = stub.path.parent().expect("the bin directory").to_path_buf();
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&base)))
                .expect("a PATH that can be joined")
        };

        // The control: each launcher started directly must start and finish.
        let text = format!("{LAUNCHER} {STATUS_TAIL}");
        let mut controls_passed = Vec::new();
        for stub in &bins {
            let mut command = Command::new(&stub.path);
            command.args(["--ade-hook", "claude_statusline"]);
            let row = Row::direct(stub, &text);
            let seen = observe(
                &row,
                Some(command),
                &empty,
                Expect::Start { resolves: false },
                deadline,
            );
            let record = read_log(&stub.log);
            let passed = seen.verdict == Verdict::Observed
                && seen.summary == format!("started(exit={STUB_EXIT})")
                && record.starts == 1;
            controls_passed.push((stub.label, passed));
        }
        let all_controls = controls_passed.iter().all(|(_, passed)| *passed);
        let without_admin = match elevated {
            Some(true) => "not_proven_the_token_is_elevated",
            None => "not_proven_the_token_could_not_be_read",
            Some(false) if !(spaced_made && plain_made) => "not_proven_a_copy_was_not_made",
            Some(false) if !all_controls => "not_proven_a_launcher_did_not_start_directly",
            Some(false) => "proven",
        };
        emit(&format!(
            "{MARK} ENV elevated={elevated:?} symlink_attempt={symlink:?} copies_made={} controls_passed={all_controls} launcher_made_without_administrator_rights={without_admin}",
            spaced_made && plain_made
        ));

        let profile = fixture_profile(root);
        let shells = bare_name_shells(&profile, deadline);
        let mut tally = Tally::default();
        let mut recs: Vec<Rec> = Vec::new();

        // Ways 1 and 2, in the three shells the PM named. Way 2 needs a long folder name with a
        // space, and a volume that keeps short names.
        let plain_stub = make_stub(root, "plain_path", "nospace-path");
        let long_stub = make_stub(root, "long_folder", "a long folder name with a space");
        let slashes = plain_stub.path.to_string_lossy().replace('\\', "/");
        let short = short_path(&long_stub.path);
        let short_text = short
            .as_ref()
            .map(|path| path.to_string_lossy().replace('\\', "/"));
        let same_as_long = short.as_ref().is_some_and(|path| {
            comparable(&path.to_string_lossy()) == comparable(&long_stub.path.to_string_lossy())
        });
        let leads_there = short.as_ref().is_some_and(|path| {
            matches!((fs::canonicalize(path), fs::canonicalize(&long_stub.path)), (Ok(a), Ok(b)) if a == b)
        });
        emit(&format!(
            "{MARK} SHORTPATH long={:?} GetShortPathNameW={short_text:?} same_as_long_path={same_as_long} leads_to_the_same_file={leads_there}",
            long_stub.path
        ));
        let slash_plain = slashes
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '_' | '-' | '~'));
        let short_usable = short_text.as_ref().filter(|text| {
            !same_as_long
                && leads_there
                && text.chars().all(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '_' | '-' | '~')
                })
        });
        for shell in shells.iter().filter(|shell| {
            matches!(
                shell.label,
                "powershell.exe -NoProfile" | "pwsh.exe -NoProfile" | "git-bash -l -c"
            )
        }) {
            // (case, stub, the program of the command or the reason it is not usable)
            let ways: [(&str, &Stub, Result<String, &str>); 2] = [
                (
                    "step1_forward_slashes",
                    &plain_stub,
                    if slash_plain {
                        Ok(slashes.clone())
                    } else {
                        Err("the path of the fixture is not plain")
                    },
                ),
                (
                    "step2_short_path",
                    &long_stub,
                    match short_usable {
                        Some(text) => Ok(text.clone()),
                        None => {
                            Err("the volume keeps no short names, or the short path is not usable")
                        }
                    },
                ),
            ];
            for (case, stub, program) in ways {
                let way = if case.starts_with("step1") { 1 } else { 2 };
                match program {
                    Ok(program) => {
                        let command_text = format!("{program} {STATUS_TAIL}");
                        let row = Row::new(case, shell, stub, "path_in_the_command", &command_text);
                        let command = shell.command(&row_text(shell.kind, &command_text));
                        let seen = observe(
                            &row,
                            command,
                            &empty,
                            Expect::Start { resolves: false },
                            deadline,
                        );
                        emit(&format!(
                            "{MARK} SUMMARY case={case} shell={:?} {}",
                            shell.label, seen.summary
                        ));
                        tally.add(&seen.verdict, format!("{case} {}", shell.label));
                        recs.push(Rec::of(
                            way,
                            shell.label,
                            "path_in_the_command",
                            stub.label,
                            &seen,
                        ));
                    }
                    Err(reason) => {
                        emit(&format!(
                            "{MARK} OBS case={case} shell={:?} version={:?} stub={} mode=path_in_the_command status=not_proven reason={reason:?}",
                            shell.label, shell.version, stub.label
                        ));
                        emit(&format!(
                            "{MARK} SUMMARY case={case} shell={:?} not_proven",
                            shell.label
                        ));
                        tally.add(&Verdict::NotProven, String::new());
                        recs.push(Rec::of(
                            way,
                            shell.label,
                            "path_in_the_command",
                            stub.label,
                            &Seen::not_proven(reason),
                        ));
                    }
                }
            }
        }

        // Way 3, the bare name, in every mode, each with its matched control.
        for shell in &shells {
            for with_bin in [true, false] {
                let mut parts = Vec::new();
                for stub in &bins {
                    let path = path_for(stub);
                    let mode = if with_bin {
                        "bin_first_on_path"
                    } else {
                        "bin_not_on_path"
                    };
                    let row = Row::new("step3_bare_name", shell, stub, mode, &text);
                    let command = if shell.available() {
                        shell.command_with_path(
                            &row_text(shell.kind, &text),
                            with_bin.then_some(path.as_os_str()),
                        )
                    } else {
                        None
                    };
                    let expect = if with_bin {
                        Expect::Start { resolves: true }
                    } else {
                        Expect::NotFound
                    };
                    let seen = observe(&row, command, &empty, expect, deadline);
                    parts.push(format!("{}={}", stub.label, seen.summary));
                    tally.add(
                        &seen.verdict,
                        format!("step3_bare_name {} {mode} {}", shell.label, stub.label),
                    );
                    recs.push(Rec::of(3, shell.label, mode, stub.label, &seen));
                }
                let label = shell.label;
                let line = parts.join(" ");
                let mode = if with_bin {
                    "bin_first_on_path"
                } else {
                    "bin_not_on_path"
                };
                emit(&format!(
                    "{MARK} SUMMARY case=step3_bare_name shell={label:?} mode={mode} {line}"
                ));
            }
        }
        // One line for each way in each of the three shells the PM named, printed after every row.
        let mut failures = Vec::new();
        for way in [1u8, 2, 3] {
            for shell in PROOF_SHELLS {
                let (result, reason) = proof(&recs, way, shell);
                emit(&format!(
                    "{MARK} PROOF way={way} shell={shell:?} result={result} reason={reason:?}"
                ));
                // Way 1 is the form ADE writes first and run 51096173589 already started it in
                // these shells: a completed row that did not start it fails the test. Ways 2 and 3
                // are a decision, not a failure.
                if way == 1 && result == "not_started" {
                    failures.push(format!("way 1 did not start in {shell}: {reason}"));
                }
            }
        }
        let seconds = started_at.elapsed().as_secs();
        emit(&format!(
            "{MARK} DONE planned={} observed={} not_proven={} failed={} seconds={seconds}",
            tally.planned,
            tally.observed,
            tally.not_proven,
            tally.failed.len()
        ));
        for (label, passed) in controls_passed {
            if !passed {
                failures.push(format!(
                    "the launcher did not start and finish when run directly ({label} bin), so no shell observation proves anything"
                ));
            }
        }
        let expected = 2 * 3 + shells.len() * 4;
        if tally.planned != expected {
            failures.push(format!(
                "every planned ADE-423 observation must be made: {} of {expected}",
                tally.planned
            ));
        }
        for what in tally.failed {
            failures.push(format!("a negative control did not hold: {what}"));
        }
        failures
    }

    const CODEX_BUDGET: Duration = Duration::from_secs(90);

    /// ADE-426: the final string for a stub in `<data>/bin`, in the shells Codex runs a hook in.
    /// Returns the rows that ran and are wrong.
    fn prove_codex_hook(root: &Path, deadline: Instant) -> Vec<String> {
        const EVENT: &str = "SessionStart";
        let args = ["--ade-hook", "codex_hook", EVENT];
        let stubs = [
            (
                make_stub(root, "codex_spaced", "codex data with space\\bin"),
                true,
            ),
            (make_stub(root, "codex_plain", "codex-data\\bin"), false),
        ];
        let shells = [
            (
                "powershell.exe",
                Kind::CodexPowerShell,
                windows_powershell(),
            ),
            ("pwsh.exe", Kind::CodexPowerShell, find_on_path("pwsh.exe")),
            ("cmd.exe /C quoted", Kind::CodexCmd, None),
        ]
        .map(|(label, kind, program)| Shell::new(label, kind, program, deadline));
        let mut failures = Vec::new();
        for shell in &shells {
            for (stub, spaced) in &stubs {
                let text = windows_shell_hook_command(&stub.path.to_string_lossy(), &args);
                let cell = Cell {
                    tag: "ADE-426",
                    shell: shell.label,
                    version: &shell.version,
                    stub,
                    candidate: "command_windows",
                    text: &text,
                };
                let unavailable = (!shell.available()).then_some("shell not found on this runner");
                let observation = execute(&cell, shell.command(&text), unavailable, deadline);
                let record = read_log(&stub.log);
                let right = record.starts == 1
                    && record.args == args
                    && record.stdin_bytes == Some(PAYLOAD.len() as u64)
                    && observation.summary == format!("started(exit={STUB_EXIT})");
                let expected = !(*spaced && matches!(shell.kind, Kind::CodexCmd));
                let result = match observation.started {
                    None => "not_proven",
                    Some(_) if right => "proven",
                    Some(false) if !expected => "not_started_as_expected",
                    Some(_) => "failed",
                };
                emit(&format!(
                    "ADE-426 PROOF shell={:?} stub={} result={result}",
                    shell.label, stub.label
                ));
                if result == "failed" {
                    failures.push(format!(
                        "{} {} {}",
                        shell.label, stub.label, observation.summary
                    ));
                }
            }
        }
        failures
    }

    const SHELL_BUDGET: Duration = Duration::from_secs(60);

    /// ADE-425: a configured command line through `hook_shell_command`. Returns the rows that did
    /// not start the stub as the line says.
    fn prove_shell_command(root: &Path, deadline: Instant) -> Vec<String> {
        const ARGS: [&str; 3] = ["--ade-hook", "claude_statusline", "two words"];
        let tail = r#"--ade-hook claude_statusline "two words""#;
        let spaced = make_stub(root, "shell_spaced", "shell dir with space");
        let plain = make_stub(root, "shell_plain", "shell-dir");
        let quoted = |stub: &Stub| format!("\"{}\" {tail}", stub.path.display());
        let cases = [
            (
                "path with a space through /D /S /C",
                &spaced,
                quoted(&spaced),
            ),
            (
                "path with a space and own outer quotes through /D /S /C",
                &spaced,
                format!("\"{}\"", quoted(&spaced)),
            ),
            (
                "path without a space through /D /S /C",
                &plain,
                format!("{} {tail}", plain.path.display()),
            ),
        ];
        let shell = Shell::new(
            "cmd.exe via hook_shell_command",
            Kind::AdeCmd,
            None,
            deadline,
        );
        let mut failures = Vec::new();
        for (case, stub, text) in &cases {
            let cell = Cell {
                tag: "ADE-425",
                shell: shell.label,
                version: &shell.version,
                stub,
                candidate: "shell_command",
                text,
            };
            let observation = execute(&cell, shell.command(text), None, deadline);
            let record = read_log(&stub.log);
            let right = record.starts == 1
                && record.args == ARGS
                && record.stdin_bytes == Some(PAYLOAD.len() as u64)
                && observation.summary == format!("started(exit={STUB_EXIT})");
            let result = if right { "proven" } else { "failed" };
            emit(&format!("ADE-425 PROOF case={case:?} result={result}"));
            if !right {
                failures.push(format!("{case}: {}", observation.summary));
            }
        }
        failures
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
                tag: "ADE-414",
                shell: "direct (no shell)",
                version: "n/a",
                stub,
                candidate: "control",
                text: &text,
            };
            let observation = execute(&cell, Some(command), None, deadline);
            controls.push((stub.label, observation.started));
        }

        let shells = shells(deadline);
        let mut observations = Vec::new();
        for shell in &shells {
            for stub in &stubs {
                let mut parts = Vec::new();
                for (name, text) in candidates(stub) {
                    let unavailable =
                        (!shell.available()).then_some("shell not found on this runner");
                    let cell = Cell {
                        tag: "ADE-414",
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

        // ADE-425, ADE-426 and ADE-423: their lines are printed before any assertion below can stop
        // the run.
        let shell_failures = prove_shell_command(&root, Instant::now() + SHELL_BUDGET);
        let codex_failures = prove_codex_hook(&root, Instant::now() + CODEX_BUDGET);
        let bare_name_failures = prove_status_line(&root, Instant::now() + STATUS_BUDGET);

        for (label, started) in controls {
            assert_eq!(
                started,
                Some(true),
                "the stub did not start when run directly ({label} path), so no shell observation proves anything"
            );
        }
        assert_eq!(made, planned, "every planned observation must be made");
        assert!(bare_name_failures.is_empty(), "{bare_name_failures:?}");
        assert!(codex_failures.is_empty(), "{codex_failures:?}");
        assert!(shell_failures.is_empty(), "{shell_failures:?}");
    }
}
