use std::{
    env, fs,
    fs::File,
    io::{self, BufRead, BufReader, Write},
    path::{Component, Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    thread,
    time::Duration,
};

use ade_core::claude::{Transcript, status_line_programs};
use ade_platform::{HostOs, host_os, quote_hook_argument};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const HOOKS: &str = include_str!("../../tests/fixtures/claude/recorded.json");
const RESPONSE: &str = include_str!("../../tests/fixtures/claude/recorded-response.json");
const CHECKPOINT: &str = "ade_replay_checkpoint";

fn main() -> ExitCode {
    let mut args = env::args().skip(1).peekable();
    if args.len() == 1 && args.next_if_eq("--version").is_some() {
        println!("2.1.341 (ade-replay)");
        return ExitCode::SUCCESS;
    }
    match Launch::parse(args).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ade-replay: {error}");
            ExitCode::FAILURE
        }
    }
}

struct Launch {
    id: String,
    resume: bool,
    settings: PathBuf,
    name: String,
    model: String,
    effort: String,
    prompt: Option<String>,
}

impl Launch {
    fn parse(args: impl Iterator<Item = String>) -> io::Result<Self> {
        let mut args = args.peekable();
        let mut session = None;
        let mut settings = None;
        let mut name = "Sandbox agent".into();
        let mut model = "ade-replay".into();
        let mut effort = "high".into();
        let mut prompt = None;
        while let Some(arg) = args.next() {
            let value = || invalid(format!("{arg} needs a value"));
            match arg.as_str() {
                "--session-id" | "--resume" if session.is_none() => {
                    let id = args.next().ok_or_else(value)?;
                    Uuid::parse_str(&id).map_err(|_| invalid("invalid session UUID"))?;
                    session = Some((id, arg == "--resume"));
                }
                "--settings" => settings = Some(PathBuf::from(args.next().ok_or_else(value)?)),
                "--name" => name = args.next().ok_or_else(value)?,
                "--model" => model = args.next().ok_or_else(value)?,
                "--effort" => effort = args.next().ok_or_else(value)?,
                // A role with full access launches as Claude Code does; a replay asks for nothing.
                "--permission-mode" => drop(args.next().ok_or_else(value)?),
                // What ADE tells every role; a replay follows its script.
                "--append-system-prompt" => drop(args.next().ok_or_else(value)?),
                "--" => {
                    prompt = args.next();
                    break;
                }
                _ if !arg.starts_with('-') => {
                    prompt = Some(arg);
                    break;
                }
                _ => return Err(invalid(format!("unknown launch option {arg}"))),
            }
        }
        if args.peek().is_some() {
            return Err(invalid("expected one launch prompt"));
        }
        let (id, resume) = session.ok_or_else(|| invalid("pass --session-id or --resume"))?;
        let settings = settings
            .filter(|path| path.is_absolute())
            .ok_or_else(|| invalid("--settings must be an absolute ADE launch settings path"))?;
        Ok(Self {
            id,
            resume,
            settings,
            name,
            model,
            effort,
            prompt,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    name: String,
    pace_ms: u64,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    Prompt { text: String },
    Approval { path: String },
    Edit { path: String, text: String },
    Commit { path: String, message: String },
    Reply { text: String, usage: Usage },
    Idle,
    Output { text: String },
    Limit { reset_after_secs: u32 },
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Usage {
    input_tokens: u32,
    cache_read_input_tokens: u32,
    cache_creation_input_tokens: u32,
    output_tokens: u32,
}

struct Replay {
    launch: Launch,
    cwd: PathBuf,
    path: PathBuf,
    transcript: File,
    hooks: Hooks,
    response: Value,
    prompt_step: usize,
}

fn run(launch: Launch) -> io::Result<()> {
    let cwd = env::current_dir()?.canonicalize()?;
    let home = absolute_env("CLAUDE_CONFIG_DIR")?;
    let bytes = fs::read(absolute_env("ADE_REPLAY_SCENARIO")?)?;
    let hash = STANDARD.encode(Sha256::digest(&bytes));
    let scenario: Scenario = serde_json::from_slice(&bytes)?;
    let hooks = Hooks::load(&launch.settings)?;
    let response = serde_json::from_str(RESPONSE)?;
    let (path, transcript, start) = open_transcript(&home, &launch, &hash, scenario.steps.len())?;
    let mut replay = Replay {
        launch,
        cwd,
        path,
        transcript,
        hooks,
        response,
        prompt_step: start,
    };
    if scenario
        .steps
        .iter()
        .any(|step| matches!(step, Step::Edit { .. } | Step::Commit { .. }))
    {
        replay.check_worktree()?;
    }
    let pace = Duration::from_millis(scenario.pace_ms);
    println!("[ade-replay] {}: {}", replay.launch.name, scenario.name);
    replay.hook(
        "SessionStart",
        if replay.launch.resume {
            "start_resume"
        } else {
            "SessionStart"
        },
        json!({}),
    )?;
    replay.statusline(start, None)?;
    thread::sleep(pace);
    if start == scenario.steps.len() {
        println!("[ade-replay] Scenario already complete");
        if !matches!(scenario.steps.last(), Some(Step::Limit { .. })) {
            replay.idle()?;
            thread::sleep(pace);
        }
    }
    for (index, step) in scenario.steps.into_iter().enumerate().skip(start) {
        replay.step(index, step)?;
        replay.append(json!({"type": CHECKPOINT, "scenario": hash, "next": index + 1}))?;
        thread::sleep(pace);
    }
    println!("[ade-replay] Complete: {}", scenario.name);
    replay.hook("SessionEnd", "SessionEnd", json!({}))
}

fn open_transcript(
    home: &Path,
    launch: &Launch,
    hash: &str,
    len: usize,
) -> io::Result<(PathBuf, File, usize)> {
    if launch.resume {
        let path = Transcript::find(home, &launch.id)?
            .ok_or_else(|| invalid("no replay transcript for this session"))?
            .path;
        let mut next = None;
        for line in BufReader::new(File::open(&path)?).lines() {
            let row: Value = serde_json::from_str(&line?)?;
            if row["type"] == CHECKPOINT {
                let step = row["next"].as_u64().and_then(|n| usize::try_from(n).ok());
                next = Some(
                    step.filter(|n| row["scenario"] == hash && *n <= len)
                        .filter(|n| next.map_or(*n == 0, |prev| *n == prev + 1))
                        .ok_or_else(|| invalid("replay checkpoint does not match this scenario"))?,
                );
            }
        }
        let next = next.ok_or_else(|| invalid("the session is not an ade-replay session"))?;
        let file = File::options().append(true).open(&path)?;
        return Ok((path.canonicalize()?, file, next));
    }

    let dir = home.join("projects/ade-replay");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.jsonl", launch.id));
    let mut file = File::create_new(&path)?;
    append_line(
        &mut file,
        &json!({"type": CHECKPOINT, "scenario": hash, "next": 0}),
    )?;
    Ok((path.canonicalize()?, file, 0))
}

impl Replay {
    fn step(&mut self, index: usize, step: Step) -> io::Result<()> {
        match step {
            Step::Prompt { text } => {
                let prompt = self.launch.prompt.take().unwrap_or(text);
                println!("> {prompt}");
                self.prompt_step = index;
                self.append(json!({
                    "type": "user",
                    "sessionId": self.launch.id,
                    "timestamp": Utc::now().to_rfc3339(),
                    "message": {"role": "user", "content": prompt}
                }))?;
                self.hook(
                    "UserPromptSubmit",
                    "UserPromptSubmit",
                    json!({"prompt": prompt}),
                )
            }
            Step::Approval { path } => {
                let file = self.file(&path)?;
                println!("Approval requested to write {path}");
                self.hook(
                    "PermissionRequest",
                    "PermissionRequest",
                    json!({"tool_name": "Write", "tool_input": {"file_path": file}}),
                )
            }
            Step::Edit { path, text } => {
                let file = self.file(&path)?;
                fs::write(&file, &text)?;
                println!("Wrote {path}");
                self.hook(
                    "PostToolUse",
                    "PostToolUse",
                    json!({
                        "tool_name": "Write",
                        "tool_input": {"file_path": file, "content": text},
                        "tool_response": {"filePath": file}
                    }),
                )
            }
            Step::Commit { path, message } => {
                self.file(&path)?;
                self.git_ok(["add", "--intent-to-add", "--", &path])?;
                match self
                    .git()
                    .args(["diff", "--quiet", "HEAD", "--", &path])
                    .status()?
                    .code()
                {
                    Some(0) => println!("Already committed {path}"),
                    Some(1) => self.git_ok(["commit", "--only", "-m", &message, "--", &path])?,
                    _ => return Err(io::Error::other("git diff failed")),
                }
                self.hook(
                    "PostToolUse",
                    "PostToolUse",
                    json!({
                        "tool_name": "Bash",
                        "tool_input": {"command": "git commit"},
                        "tool_response": {"stdout": message}
                    }),
                )
            }
            Step::Reply { text, usage } => {
                let mut row = self.response.clone();
                row["timestamp"] = json!(Utc::now().to_rfc3339());
                row["sessionId"] = json!(self.launch.id);
                row["ade_replay"] = json!(true);
                row["message"]["id"] = json!(format!("msg_replay_{index}"));
                row["message"]["model"] = json!(self.launch.model);
                row["message"]["role"] = json!("assistant");
                row["message"]["content"] = json!([{"type": "text", "text": text}]);
                row["message"]["usage"] = serde_json::to_value(usage)?;
                self.append(row)?;
                println!("{text}");
                self.statusline(index, None)?;
                self.hook("Stop", "Stop", json!({}))
            }
            Step::Idle => self.idle(),
            Step::Output { text } => {
                println!("{text}");
                Ok(())
            }
            Step::Limit { reset_after_secs } => {
                let resets_at = Utc::now().timestamp() + i64::from(reset_after_secs);
                println!("Simulated usage limit reached. Reset at {resets_at} (Unix time).");
                self.hook("StopFailure", "StopFailure", json!({"error": "rate_limit"}))?;
                self.statusline(index, Some(resets_at))
            }
        }
    }

    fn idle(&self) -> io::Result<()> {
        self.hook(
            "Notification",
            "idle_prompt",
            json!({"message": "Waiting for your input"}),
        )
    }

    fn hook(&self, event: &str, template: &str, fields: Value) -> io::Result<()> {
        self.hooks.send(
            &self.hooks.settings["hooks"][event][0]["hooks"][0],
            &Entry::Event(event),
            self.payload(template, fields),
        )
    }

    fn statusline(&self, index: usize, resets_at: Option<i64>) -> io::Result<()> {
        let mut fields = json!({
            "prompt_id": format!("replay-prompt-{}", self.prompt_step),
            "cost": {"total_api_duration_ms": index},
            "model": {"id": self.launch.model, "display_name": "ade-replay"},
        });
        if let Some(resets_at) = resets_at {
            fields["rate_limits"] = json!({
                "five_hour": {"used_percentage": 100.0, "resets_at": resets_at}
            });
        }
        if self.hooks.quoted.is_none() {
            match self.hooks.settings.get("statusLine") {
                // ADE registers none only when no path of its own was usable for the forwarder
                // (the bare name or the owner's line is all that is left); otherwise it is a miss.
                None => {
                    let path_possible = self
                        .hooks
                        .forwarder
                        .to_str()
                        .is_some_and(|forwarder| status_line_programs(forwarder).len() > 1);
                    return if path_possible {
                        Err(invalid("the settings lack the status line a path allowed"))
                    } else {
                        Ok(())
                    };
                }
                Some(Value::Null) => return Err(invalid("the status line is null")),
                Some(_) => {}
            }
        }
        self.hooks.send(
            &self.hooks.settings["statusLine"],
            &Entry::StatusLine,
            self.payload("statusline", fields),
        )
    }

    fn payload(&self, template: &str, fields: Value) -> Value {
        let mut payload = self.hooks.templates[template].clone();
        payload["session_id"] = json!(self.launch.id);
        payload["transcript_path"] = json!(self.path);
        payload["cwd"] = json!(self.cwd);
        if let Some(effort) = payload.get_mut("effort") {
            effort["level"] = json!(self.launch.effort);
        }
        for (key, value) in fields.as_object().expect("hook fields are an object") {
            payload[key] = value.clone();
        }
        payload
    }

    fn append(&mut self, row: Value) -> io::Result<()> {
        append_line(&mut self.transcript, &row)
    }

    fn file(&self, name: &str) -> io::Result<PathBuf> {
        let mut parts = Path::new(name).components();
        let valid = matches!(parts.next(), Some(Component::Normal(part)) if part == name)
            && parts.next().is_none()
            && !name.eq_ignore_ascii_case(".git")
            && !name.contains(['\\', ':']);
        if !valid {
            return Err(invalid("replay edits need a root-level file name"));
        }
        let path = self.cwd.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() => Err(invalid("replay edits need a regular file")),
            Ok(_) => Ok(path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(path),
            Err(error) => Err(error),
        }
    }

    fn check_worktree(&self) -> io::Result<()> {
        let output = self.git().args(["rev-parse", "--show-toplevel"]).output()?;
        if output.status.success()
            && Path::new(String::from_utf8_lossy(&output.stdout).trim_end()).canonicalize()?
                == self.cwd
        {
            Ok(())
        } else {
            Err(invalid(
                "start replay at the root of a sandbox Git worktree",
            ))
        }
    }

    fn git(&self) -> Command {
        let mut git = Command::new("git");
        for (key, _) in env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("GIT_"))
        {
            git.env_remove(key);
        }
        // ADE owns the generation directory and writes only the launch settings there.
        let unused = self.launch.settings.with_extension("replay-unused");
        git.current_dir(&self.cwd)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &unused)
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .args([
                "-c",
                "user.name=ADE Replay",
                "-c",
                "user.email=replay@example.invalid",
                "-c",
                &format!("core.hooksPath={}", unused.display()),
                "-c",
                "core.fsmonitor=false",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "maintenance.auto=false",
            ]);
        git
    }

    fn git_ok<const N: usize>(&self, args: [&str; N]) -> io::Result<()> {
        if self.git().args(args).status()?.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("git {} failed", args[0])))
        }
    }
}

/// One entry ADE registers in the settings file: a hook of an event, or the status line.
enum Entry<'a> {
    Event(&'a str),
    StatusLine,
}

impl Entry<'_> {
    /// The words after `--ade-hook`.
    fn words(&self) -> Vec<&str> {
        match self {
            Self::Event(event) => vec!["claude_hook", *event],
            Self::StatusLine => vec!["claude_statusline"],
        }
    }
}

struct Hooks {
    forwarder: PathBuf,
    /// The quoted forwarder of the shell-string shape (Linux and macOS). `None` for the Windows
    /// exec form, where each hook entry names the forwarder and its `args` itself.
    quoted: Option<String>,
    settings: Value,
    templates: Value,
}

impl Hooks {
    fn load(path: &Path) -> io::Result<Self> {
        let settings: Value = serde_json::from_slice(&fs::read(path)?)?;
        // The shape comes from the platform: the exec form on Windows (a hook entry has `args`, and
        // its `command` is the forwarder's path), the quoted string on Linux and macOS. The other
        // shape is refused, so an old overlay cannot pass on Windows nor an exec one elsewhere.
        let windows = host_os() == HostOs::Windows;
        let sample = &settings["hooks"]["Stop"][0]["hooks"][0];
        if windows != sample["args"].is_array() {
            return Err(invalid(if windows {
                "a Windows overlay registers its hooks in exec form"
            } else {
                "a Linux or macOS overlay registers its hooks as quoted strings"
            }));
        }
        let (program, quoted) = if windows {
            let program = sample["command"]
                .as_str()
                .ok_or_else(|| invalid("invalid ADE hook executable"))?;
            (program.to_owned(), None)
        } else {
            let quoted = settings["statusLine"]["command"]
                .as_str()
                .and_then(|line| line.strip_suffix(" --ade-hook claude_statusline"))
                .ok_or_else(|| invalid("settings lack the ADE status line command"))?;
            let program = quoted
                .strip_prefix('\'')
                .and_then(|path| path.strip_suffix('\''))
                .map(|path| path.replace("'\\''", "'"))
                .or_else(|| {
                    quoted
                        .strip_prefix('"')
                        .and_then(|path| path.strip_suffix('"'))
                        .map(str::to_owned)
                })
                .filter(|path| quote_hook_argument(path) == quoted)
                .ok_or_else(|| invalid("invalid ADE hook executable quoting"))?;
            (program, Some(quoted.to_owned()))
        };
        let forwarder = PathBuf::from(program);
        if !forwarder.is_absolute()
            || !matches!(
                forwarder.file_name().and_then(|file| file.to_str()),
                Some("ade-core" | "ade-core.exe")
            )
        {
            return Err(invalid("expected an absolute ade-core forwarder path"));
        }
        Ok(Self {
            forwarder,
            quoted,
            settings,
            templates: serde_json::from_str(HOOKS)?,
        })
    }

    /// Whether `command` is the entry ADE registers for `entry`, and so a command that a client
    /// would run. Shell-string shape (Linux and macOS): the one exact string. Exec form
    /// (Windows): an event hook names the forwarder as its `command` and the complete argument
    /// list as `args`, with no `shell` field, so a string-form entry beside exec-form ones does
    /// not pass. The status line has no `args`: its one string is a program ADE can name the
    /// forwarder by (`status_line_programs`) and the tail, and nothing else.
    fn registered(&self, command: &Value, entry: &Entry) -> bool {
        if command["type"] != "command" {
            return false;
        }
        let words = entry.words();
        let Some(quoted) = &self.quoted else {
            return match entry {
                Entry::Event(_) => {
                    let mut args = vec!["--ade-hook"];
                    args.extend(words.iter().copied());
                    command["command"].as_str() == self.forwarder.to_str()
                        && command["args"] == json!(args)
                        && command.get("shell").is_none()
                }
                Entry::StatusLine => {
                    let tail = format!(" --ade-hook {}", words.join(" "));
                    command.get("args").is_none()
                        && command["command"].as_str().is_some_and(|line| {
                            line.strip_suffix(&tail).is_some_and(|program| {
                                self.forwarder.to_str().is_some_and(|forwarder| {
                                    status_line_programs(forwarder).iter().any(|p| p == program)
                                })
                            })
                        })
                }
            };
        };
        command["command"] == format!("{quoted} --ade-hook {}", words.join(" "))
    }

    fn send(&self, command: &Value, entry: &Entry, payload: Value) -> io::Result<()> {
        if !self.registered(command, entry) {
            return Err(invalid(format!(
                "missing ADE hook: {}",
                entry.words().join(" ")
            )));
        }
        let args = entry.words();
        let body = serde_json::to_vec(&payload)?;
        let mut child = Command::new(&self.forwarder)
            .arg("--ade-hook")
            .args(args)
            .env_remove("ADE_CHAIN_STATUSLINE")
            .stdin(Stdio::piped())
            .spawn()?;
        let input = child
            .stdin
            .take()
            .expect("piped hook stdin")
            .write_all(&body);
        let status = child.wait()?;
        input?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other("ADE hook forwarder failed"))
        }
    }
}

fn absolute_env(name: &str) -> io::Result<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| invalid(format!("{name} must be set to an absolute path")))
}

fn append_line(file: &mut File, row: &Value) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(row)?;
    bytes.push(b'\n');
    file.write_all(&bytes)
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
