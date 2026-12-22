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
//! ADE-423 adds the second part, the `ADE-423` lines: whether the status line's bare name,
//! `ade-hook.exe --ade-hook claude_statusline`, starts through a PATH built the way
//! `cli_environment` builds it (`<data>/bin` first), in Windows PowerShell 5.1 and PowerShell 7
//! without a profile, with the profile files the runner has, and with a fixture profile that edits
//! PATH, and in Git Bash with and without `-l`; and whether the launcher in `<data>/bin` was made
//! without administrator rights. The launcher is made by `ade_platform::link_executable`, the
//! function `ade_memory::launcher::install_link` calls, which is a copy on Windows.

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

    use ade_platform::{hook_shell_command, link_executable, quote_hook_argument};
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
    }

    impl Shell {
        fn new(label: &'static str, kind: Kind, program: Option<PathBuf>) -> Self {
            let mut shell = Shell {
                label,
                kind,
                program,
                version: "not found".to_owned(),
                profile: None,
            };
            shell.detect_version();
            shell
        }

        /// The version line of the shell. A PowerShell is asked with `-NoProfile`, so that a
        /// profile's output cannot become the version.
        fn detect_version(&mut self) {
            if !self.available() {
                return;
            }
            let command = match self.kind {
                Kind::PowerShell | Kind::PowerShellProfile | Kind::PowerShellFixture => {
                    self.program.as_ref().map(|program| {
                        let mut command = Command::new(program);
                        command
                            .args(["-NoProfile", "-NonInteractive", "-Command"])
                            .arg("$PSVersionTable.PSVersion.ToString()");
                        command
                    })
                }
                Kind::GitBash { .. } => self.command("echo $BASH_VERSION"),
                Kind::AdeCmd | Kind::CodexCmd | Kind::PlainCmd => self.command("ver"),
            };
            self.version = command.map_or_else(
                || "unknown".to_owned(),
                |command| first_line(&run(command, PROBE_LIMIT).stdout),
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

    // ADE-423: the status line's bare name.

    const LAUNCHER: &str = "ade-hook.exe";
    const STATUS_TAIL: &str = "--ade-hook claude_statusline";
    const MARK: &str = "ADE-423";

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
    fn make_launcher(root: &Path, label: &'static str, directory: &str) -> Stub {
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
        Stub {
            label,
            log: bin.join(LOG_NAME),
            path: link,
        }
    }

    /// A profile that edits PATH the way tool installers do: appends a directory, then puts
    /// another in front.
    fn fixture_profile(root: &Path) -> PathBuf {
        let path = root.join("fixture-profile.ps1");
        let text = "$env:Path = \"$env:Path;C:\\ade-423-fixture-appended\"\r\n\
                    $env:Path = \"C:\\ade-423-fixture-prepended;$env:Path\"\r\n";
        fs::write(&path, text).expect("write the fixture profile");
        path
    }

    /// The profile files a PowerShell looks for, and whether each exists on this runner.
    fn profile_files(program: &Path) -> String {
        let script = "@($PROFILE.AllUsersAllHosts, $PROFILE.AllUsersCurrentHost, \
                      $PROFILE.CurrentUserAllHosts, $PROFILE.CurrentUserCurrentHost) | \
                      ForEach-Object { $_ + ' exists=' + (Test-Path -LiteralPath $_) }";
        let mut command = Command::new(program);
        command
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(script);
        flat(&run(command, PROBE_LIMIT).stdout)
    }

    fn bare_name_shells(profile: &Path) -> Vec<Shell> {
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
            match &program {
                Some(program) => emit(&format!(
                    "{MARK} PROFILE shell={name:?} program={program:?} files={:?}",
                    profile_files(program)
                )),
                None => emit(&format!(
                    "{MARK} PROFILE shell={name:?} program=none files=\"not found\""
                )),
            }
            shells.push(Shell::new(labels[0], Kind::PowerShell, program.clone()));
            shells.push(Shell::new(
                labels[1],
                Kind::PowerShellProfile,
                program.clone(),
            ));
            shells.push(
                Shell::new(labels[2], Kind::PowerShellFixture, program)
                    .with_profile(profile.to_owned()),
            );
        }
        shells.push(Shell::new(
            "git-bash -c",
            Kind::GitBash { login: false },
            bash.clone(),
        ));
        shells.push(Shell::new(
            "git-bash -l -c",
            Kind::GitBash { login: true },
            bash,
        ));
        shells
    }

    /// The second part of the run. The PATH of a child is built as `cli_environment` builds it:
    /// the bin directory first, then the PATH the test process has. Returns what failed, so that
    /// the caller reports it after every line is printed.
    fn prove_bare_name(root: &Path, deadline: Instant) -> Vec<String> {
        let started_at = Instant::now();
        let elevated = token_elevated();
        let symlink = symlink_attempt(root);
        let bins = [
            make_launcher(root, "spaced", "dir with space"),
            make_launcher(root, "plain", "nospace"),
        ];
        let without_admin = match elevated {
            Some(false) => "proven",
            Some(true) => "not_proven_the_token_is_elevated",
            None => "not_proven_the_token_could_not_be_read",
        };
        emit(&format!(
            "{MARK} ENV elevated={elevated:?} symlink_attempt={symlink:?} launcher_made_without_administrator_rights={without_admin}"
        ));
        let base = std::env::var_os("PATH").unwrap_or_default();
        let path_for = |stub: &Stub| -> OsString {
            let bin = stub.path.parent().expect("the bin directory").to_path_buf();
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&base)))
                .expect("a PATH that can be joined")
        };

        // The control: the launcher started directly must start.
        let mut controls = Vec::new();
        let text = format!("{LAUNCHER} {STATUS_TAIL}");
        for stub in &bins {
            let mut command = Command::new(&stub.path);
            command.args(["--ade-hook", "claude_statusline"]);
            let cell = Cell {
                tag: MARK,
                shell: "direct (no shell)",
                version: "n/a",
                stub,
                candidate: "control",
                text: &text,
            };
            controls.push((
                stub.label,
                execute(&cell, Some(command), None, deadline).started,
            ));
        }

        let profile = fixture_profile(root);
        let shells = bare_name_shells(&profile);
        let mut made = 0usize;
        let mut proven = 0usize;
        let mut planned = 0usize;
        for shell in &shells {
            for with_bin in [true, false] {
                // Without `bin` on PATH the name must not start: it shows that PATH is what makes
                // the other rows start. One shell of each family is enough for that.
                if !with_bin
                    && !matches!(
                        shell.kind,
                        Kind::PowerShell | Kind::GitBash { login: false }
                    )
                {
                    continue;
                }
                let mut parts = Vec::new();
                for stub in &bins {
                    planned += 1;
                    let path = path_for(stub);
                    let unavailable =
                        (!shell.available()).then_some("shell not found on this runner");
                    let candidate = if with_bin {
                        "bare_name_bin_first_on_path"
                    } else {
                        "bare_name_bin_not_on_path"
                    };
                    let cell = Cell {
                        tag: MARK,
                        shell: shell.label,
                        version: &shell.version,
                        stub,
                        candidate,
                        text: &text,
                    };
                    let command =
                        shell.command_with_path(&text, with_bin.then_some(path.as_os_str()));
                    let observation = execute(&cell, command, unavailable, deadline);
                    made += 1;
                    proven += usize::from(observation.started.is_some());
                    parts.push(format!("{}={}", stub.label, observation.summary));
                }
                let label = shell.label;
                let line = parts.join(" ");
                let candidate = if with_bin {
                    "bare_name_bin_first_on_path"
                } else {
                    "bare_name_bin_not_on_path"
                };
                emit(&format!(
                    "{MARK} SUMMARY shell={label:?} candidate={candidate} {line}"
                ));
            }
        }
        let seconds = started_at.elapsed().as_secs();
        emit(&format!(
            "{MARK} DONE planned={planned} made={made} observed={proven} not_proven={} seconds={seconds}",
            made - proven
        ));
        let mut failures = Vec::new();
        for (label, started) in controls {
            if started != Some(true) {
                failures.push(format!(
                    "the launcher did not start when run directly ({label} bin), so no shell observation proves anything"
                ));
            }
        }
        if made != planned {
            failures.push("every planned ADE-423 observation must be made".to_owned());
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

        let shells = shells();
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

        // ADE-423: its lines are printed before any assertion below can stop the run.
        let bare_name_failures = prove_bare_name(&root, Instant::now() + BUDGET);

        for (label, started) in controls {
            assert_eq!(
                started,
                Some(true),
                "the stub did not start when run directly ({label} path), so no shell observation proves anything"
            );
        }
        assert_eq!(made, planned, "every planned observation must be made");
        assert!(bare_name_failures.is_empty(), "{bare_name_failures:?}");
    }
}
