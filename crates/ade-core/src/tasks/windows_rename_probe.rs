//! ADE-1015 probe only. Capture the holder of a test repository on error 32.

use std::{
    collections::{BTreeSet, HashMap},
    io,
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::{Arc, LazyLock, Mutex, Weak},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

static TRACES: LazyLock<Mutex<HashMap<String, Weak<Trace>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn plain(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

pub(super) struct Trace {
    start: Instant,
    events: Mutex<Vec<String>>,
}

impl Trace {
    pub(super) fn watch(path: &Path) -> Option<Arc<Self>> {
        std::env::var_os("ADE_1015_HANDLE")?;
        let trace = Arc::new(Self {
            start: Instant::now(),
            events: Mutex::default(),
        });
        TRACES
            .lock()
            .unwrap()
            .insert(plain(path).to_ascii_lowercase(), Arc::downgrade(&trace));
        Some(trace)
    }

    pub(super) fn note(&self, event: impl AsRef<str>) {
        self.events.lock().unwrap().push(format!(
            "at_us={} {}",
            self.start.elapsed().as_micros(),
            event.as_ref()
        ));
    }

    pub(super) fn git(&self, command: &mut Command, source: &str) -> io::Result<Output> {
        let child = spawn_capture(command)?;
        let pid = child.id();
        let wall_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        self.note(format!(
            "git started pid={pid} parent={} unix_ms={wall_ms} source={source} program={:?} args={:?} cwd={:?}",
            std::process::id(),
            command.get_program(),
            command.get_args(),
            command.get_current_dir()
        ));
        self.note(format!("git wait began pid={pid}"));
        let result = child.wait_with_output();
        match &result {
            Ok(output) => self.note(format!(
                "git ended and was waited for pid={pid} status={}",
                output.status
            )),
            Err(error) => self.note(format!("git wait failed pid={pid} error={error}")),
        }
        result
    }

    pub(super) fn rename_failed(&self, path: &Path, destination: &Path) {
        let failed_at = Instant::now();
        self.note("rename returned Windows error 32");
        eprintln!(
            "ADE-1015 rename failed folder={} pid={}",
            plain(path),
            std::process::id()
        );

        // Launch both snapshots before retrying. A short-lived holder can
        // leave before either snapshot sees it, so keep the internal timeline too.
        let handle = std::env::var_os("ADE_1015_HANDLE").expect("probe tool configured");
        let holders = spawn_capture(
            Command::new(handle)
                .args(["-accepteula", "-nobanner"])
                .arg(plain(path)),
        );
        let processes = spawn_capture(Command::new("pwsh").args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            r#"$ErrorActionPreference = 'Stop'
$rows = @(Get-CimInstance Win32_Process | ForEach-Object {
  [pscustomobject]@{
    id = $_.ProcessId
    parent = $_.ParentProcessId
    name = $_.Name
    started = if ($_.CreationDate) { $_.CreationDate.ToUniversalTime().ToString('o') }
    command = $_.CommandLine
  }
})
ConvertTo-Json -InputObject $rows -Compress"#,
        ]));
        retry_rename(path, destination, failed_at);
        explain_holders(holders.and_then(Child::wait_with_output), processes);
        for entry in self.events.lock().unwrap().iter() {
            eprintln!("ADE-1015 {entry}");
        }
    }
}

fn spawn_capture(command: &mut Command) -> io::Result<Child> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
}

fn retry_rename(path: &Path, destination: &Path, failed_at: Instant) {
    let limit = Duration::from_secs(5);
    loop {
        match std::fs::rename(path, destination) {
            Ok(()) => {
                eprintln!(
                    "ADE-1015 first successful diagnostic rename after_ms={}",
                    failed_at.elapsed().as_millis()
                );
                return;
            }
            Err(error) if error.raw_os_error() == Some(32) && failed_at.elapsed() < limit => {}
            Err(error) => {
                eprintln!(
                    "ADE-1015 diagnostic rename still failing after_ms={} error={error}",
                    failed_at.elapsed().as_millis()
                );
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn explain_holders(holders: io::Result<Output>, processes: io::Result<Child>) {
    let ids = match holders {
        Ok(output) => {
            eprintln!("ADE-1015 Handle exit={}", output.status);
            let mut ids = BTreeSet::new();
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                eprintln!("ADE-1015 Handle {line}");
                if let Some(pid) = line
                    .split_once("pid:")
                    .and_then(|(_, after)| after.split_whitespace().next())
                    .and_then(|pid| pid.parse::<u64>().ok())
                {
                    ids.insert(pid);
                }
            }
            for line in String::from_utf8_lossy(&output.stderr).lines() {
                eprintln!("ADE-1015 Handle stderr {line}");
            }
            ids
        }
        Err(error) => {
            eprintln!("ADE-1015 Handle could not run: {error}");
            BTreeSet::new()
        }
    };
    let metadata = processes.and_then(Child::wait_with_output);
    let processes = metadata
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout).ok());
    let Some(processes) = processes else {
        eprintln!("ADE-1015 process metadata snapshot unavailable");
        return;
    };
    for pid in ids {
        if let Some(process) = processes.iter().find(|process| process["id"] == pid) {
            let command = process["command"].as_str().map(safe_command);
            eprintln!(
                "ADE-1015 holder pid={pid} name={} parent={} started={} command={command:?}",
                process["name"], process["parent"], process["started"]
            );
        } else {
            eprintln!("ADE-1015 holder pid={pid} was absent from the process metadata snapshot");
        }
    }
}

fn safe_command(line: &str) -> &str {
    let lower = line.to_ascii_lowercase();
    let sensitive = [
        "token",
        "secret",
        "password",
        "credential",
        "authorization",
        "api_key",
        "api-key",
        "github_pat_",
        "ghp_",
        "accesskey",
    ];
    if sensitive.iter().any(|word| lower.contains(word))
        || (lower.contains("://") && lower.contains('@'))
    {
        "[redacted]"
    } else {
        line
    }
}

pub(super) struct PollRead {
    trace: Arc<Trace>,
    id: u128,
    admitted: bool,
}

impl PollRead {
    pub(super) fn enter(cwd: &Path, head: &str, reason: &str, args: &[&str]) -> Option<Self> {
        let trace = TRACES
            .lock()
            .unwrap()
            .get(&plain(cwd).to_ascii_lowercase())?
            .upgrade()?;
        let id = trace.start.elapsed().as_micros();
        trace.note(format!(
            "CI read id={id} entered head={head} reason={reason} args={args:?}"
        ));
        Some(Self {
            trace,
            id,
            admitted: false,
        })
    }

    pub(super) fn admitted(&mut self) {
        self.admitted = true;
        self.trace.note(format!("CI read id={} admitted", self.id));
    }
}

impl Drop for PollRead {
    fn drop(&mut self) {
        self.trace.note(format!(
            "CI read id={} returned admitted={}",
            self.id, self.admitted
        ));
    }
}
