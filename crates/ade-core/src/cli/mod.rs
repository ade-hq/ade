//! The local `ade` command, dispatched before the core's instance lock.

mod approval;
mod args;
mod commands;
mod events;
mod mail;
mod merge;
mod output;
mod owner_pages;
mod pick;
mod repeat;
mod reviews;
mod roles;
#[cfg(test)]
pub(crate) use roles::start_rights;
mod settings;
mod sprints;
mod strictness;
mod tasks;
mod terminals;
mod wire;
mod worktrees;

use std::{
    env,
    ffi::OsString,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use ade_platform::PlatformConfig;
use serde_json::json;
use uuid::Uuid;

use crate::wire::{
    JsonObject,
    common::{AuthScheme, Error},
    session::Auth,
};

use self::{
    args::{Args, Command, HELP},
    wire::Client,
};

pub const NAME: &str = "ade";
pub const FLAG: &str = "--ade-cli";

pub(crate) fn install(data: &Path) -> std::io::Result<PathBuf> {
    ade_memory::launcher::install_link(
        data,
        ade_platform::own_exe()?,
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            "ade.exe"
        } else {
            NAME
        },
    )
}

pub fn main(raw: impl Iterator<Item = OsString>) -> ExitCode {
    let raw: Vec<_> = raw.collect();
    if raw.first().is_some_and(|word| word == "account-key") {
        return crate::ipc::account_key::helper(&raw[1..]);
    }
    let json = raw.iter().any(|arg| arg == "--json");
    match run(raw.clone(), json) {
        Ok(exit) => exit,
        Err(mut failure) => {
            repeat::offer(&mut failure, &raw);
            failure.print(json);
            ExitCode::from(failure.exit)
        }
    }
}

fn run(raw: Vec<OsString>, json: bool) -> Result<ExitCode, Failure> {
    if let Some(brief) = args::offline_brief(&raw)? {
        // Allow for JSON escapes and indentation independently of the output limit.
        let input = tasks::read_file(brief.file, "brief input", 2 * 1024 * 1024)?;
        let text = tasks::render_brief(input.as_bytes())?;
        if brief.render {
            let mut out = io::stdout().lock();
            out.write_all(text.as_bytes())
                .and_then(|()| out.flush())
                .map_err(|_| {
                    Failure::new(
                        1,
                        "output",
                        "Could not write the brief",
                        "Check standard output.",
                    )
                })?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    let line = repeat::again(&raw);
    let args = Args::parse(raw, json)?;
    match args.command {
        Command::Help => {
            println!("{HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        Command::Version => {
            let build = ade_platform::build_id();
            if json {
                println!("{}", json!({"build":build}));
            } else {
                println!("{build}");
            }
            return Ok(ExitCode::SUCCESS);
        }
        _ => {}
    }

    let identity = Identity::choose(
        env::var_os("ADE_CONTROL_FILE").map(PathBuf::from),
        env::var_os("ADE_ROLE_ID").is_some(),
        args.session.as_deref(),
    )?;
    if matches!(args.command, Command::SessionOpen(..)) && !matches!(identity, Identity::Outside) {
        return Err(Failure::usage(
            "Session open is only available outside role tabs",
        ));
    }
    if matches!(identity, Identity::Outside)
        && args.command.needs_project()
        && args.project.is_none()
    {
        return Err(Failure::usage(
            "This command needs --project KEY outside a role or session",
        ));
    }
    let config = PlatformConfig::default();
    #[cfg(feature = "test-loopback")]
    let config = PlatformConfig {
        root_override: env::var_os(crate::agents::TEST_HOOK_ROOT).map(Into::into),
        instance_suffix: env::var(crate::agents::TEST_HOOK_INSTANCE).ok(),
        ..config
    };
    let platform = ade_platform::native(config).map_err(|_| {
        Failure::new(
            7,
            "core_unreachable",
            "The ADE local endpoint is unavailable",
            "Ask the owner to check ADE.",
        )
    })?;
    let auth = identity.auth(&platform.paths.dirs().state)?;
    let session = args.session.clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| {
            Failure::new(
                1,
                "internal",
                "Could not initialize ade",
                "Run the command again.",
            )
        })?;
    runtime.block_on(async {
        let command = async {
            let mut client = Client::open(&platform, auth.clone()).await?;
            client.approval_timeout = args.approval_timeout;
            client.command = line;
            commands::execute(&mut client, args).await
        };
        let done: Result<ExitCode, Failure> = command.await;
        let over = match (&done, &session) {
            (Err(failure), Some(_)) => wire::session_over(&platform, auth, failure).await,
            _ => false,
        };
        done.map_err(|failure| match session {
            Some(name) if over => failure.reopen(
                &name,
                &format!("The session {name} is closed or has run out, open it again"),
            ),
            _ => failure,
        })
    })
}

enum Identity<'a> {
    Role(String),
    Session(&'a str),
    Outside,
}

impl<'a> Identity<'a> {
    fn choose(
        control_file: Option<PathBuf>,
        in_role: bool,
        session: Option<&'a str>,
    ) -> Result<Self, Failure> {
        if let Some(path) = control_file {
            if session.is_some() {
                return Err(Failure::usage(
                    "--session cannot be used when ADE_CONTROL_FILE is set",
                ));
            }
            Ok(Self::Role(read_proof(&path, "role capability")?))
        } else if in_role {
            Err(Failure::new(
                3,
                "unauthenticated",
                "This role tab's variables are incomplete (ADE_CONTROL_FILE is missing)",
                "Ask the lead to check the role's environment.",
            ))
        } else if let Some(name) = session {
            Ok(Self::Session(name))
        } else {
            Ok(Self::Outside)
        }
    }

    fn auth(self, state: &Path) -> Result<Auth, Failure> {
        let (scheme, proof) = match self {
            Self::Role(proof) => (AuthScheme::RoleCapability, Some(proof)),
            Self::Session(name) => {
                let file = state.join("cli").join(name);
                let proof = read_proof(&file, "CLI session").map_err(|failure| {
                    if matches!(file.try_exists(), Ok(false)) {
                        let what = format!("There is no session {name} here, open it");
                        failure.reopen(name, &what)
                    } else {
                        failure
                    }
                })?;
                (AuthScheme::CliApproval, Some(proof))
            }
            Self::Outside => (AuthScheme::CliApproval, None),
        };
        Ok(Auth { scheme, proof })
    }
}

fn read_proof(path: &Path, source: &str) -> Result<String, Failure> {
    let read = || {
        let mut proof = String::new();
        File::open(path)
            .ok()?
            .take(257)
            .read_to_string(&mut proof)
            .ok()?;
        (proof.len() <= 256 && !proof.trim().is_empty()).then(|| proof.trim().to_owned())
    };
    read().ok_or_else(|| {
        Failure::new(
            3,
            "unauthenticated",
            format!("Could not read the {source} file"),
            "Ask the lead or owner to check the caller's access.",
        )
    })
}

struct Failure {
    exit: u8,
    error: Error,
    hint: &'static str,
    awaited_approval: bool,
    /// The answer to a read did not come in the time the command waits for it, while the
    /// connection stood. Not printed.
    late: bool,
}

impl Failure {
    fn new(
        exit: u8,
        code: impl Into<String>,
        message: impl Into<String>,
        hint: &'static str,
    ) -> Self {
        Self {
            exit,
            error: Error {
                code: code.into(),
                message: message.into(),
                retryable: false,
                admitted: false,
                details: JsonObject::new(),
            },
            hint,
            awaited_approval: false,
            late: false,
        }
    }

    fn usage(message: impl Into<String>) -> Self {
        Self::new(2, "usage", message, "Run ade --help for command syntax.")
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self::new(
            1,
            "not_found",
            message,
            "Check the key or id and the selected project.",
        )
    }

    /// The core knows only that a proof is none of its own. The caller named the session, and its
    /// proof lies here only after `ade session open`, so `ade` can say more (control.md 3.4).
    fn reopen(mut self, name: &str, what: &str) -> Self {
        self.error.message =
            format!("{what} with: ade session open {name} --project KEY --set SET");
        self.hint = "KEY and SET (pm, lead or duty) as before. The owner approves it in adehq.";
        self
    }

    fn wire(error: Error) -> Self {
        let (exit, hint) = match error.code.as_str() {
            // The task's chain shut the caller out, and the core's message says what helps.
            "permission_denied" if error.details.contains_key("task_key") => {
                if error.message.contains(": ade ") {
                    (3, "Use the command in the message.")
                } else {
                    (3, "Ask the owner.")
                }
            }
            "permission_denied" | "unauthenticated" | "capability_revoked" | "session_expired" => {
                (3, "Ask a role whose set allows this operation.")
            }
            "approval_required" => (6, "Run the same command after the owner decides."),
            "approval_invalid"
                if error
                    .details
                    .get("reason")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|reason| {
                        matches!(reason, "pending" | "denied" | "expired" | "terms_changed")
                    }) =>
            {
                (6, "Run the same command after the owner decides.")
            }
            "not_found" => (1, "Check the key or id and the selected project."),
            // Whoever comes second, as a lead whose worker adehq has just started itself.
            "role_running" => (
                1,
                "The agent already runs, and nothing else was started: ade role show KEY shows it.",
            ),
            "not_ready" => (
                1,
                "adehq is still starting. Run the command again in a few seconds.",
            ),
            // The core opens a store that something else held as soon as it is free (core-ipc 6.2).
            "store_unavailable"
                if error
                    .details
                    .get("state")
                    .and_then(serde_json::Value::as_str)
                    == Some("locked") =>
            {
                (
                    1,
                    "Another copy of adehq or another program is holding the database. adehq opens it by itself once it is free; run the command again then.",
                )
            }
            "store_unavailable" => (1, "Check the database status in adehq."),
            // The core does not fetch, and `checked` cannot show a remote that was never fetched.
            "branch_not_merged_or_pushed" => (
                1,
                "If the project has a remote, run git fetch --all and repeat the command: the commit may be merged or pushed already. Otherwise merge it into the main branch, or push it with git push -u REMOTE BRANCH. Once it is pushed, the folder can go without --delete-branch; deleting the branch too needs its commits in the main branch.",
            ),
            "branch_not_merged" => (
                1,
                "Run git fetch --all and repeat the command: the branch may be merged already. Otherwise leave out --delete-branch, and the folder goes while the branch stays. Deleting the branch needs its commits in the main branch.",
            ),
            _ => (1, "Check the reported error before trying again."),
        };
        Self {
            exit,
            error,
            hint,
            awaited_approval: false,
            late: false,
        }
    }

    fn unknown(op_id: Option<Uuid>) -> Self {
        let mut failure = Self::new(
            5,
            "unknown",
            "The core's answer was lost",
            if op_id.is_some() {
                "Look up the outcome with ade operation OP_ID before repeating the command."
            } else {
                "Check the current state in ADE before repeating."
            },
        );
        failure.error.details = if let Some(id) = op_id {
            json!({"op_id":id})
        } else {
            json!({})
        }
        .as_object()
        .expect("object")
        .clone();
        failure
    }

    fn print(&self, json: bool) {
        if json {
            let mut error = serde_json::to_value(&self.error).expect("error serializes");
            if self.exit == 5 {
                error["outcome"] = self.error.code.clone().into();
            }
            eprintln!("{error}");
        } else {
            let message = self.error.message.replace(['\r', '\n'], " ");
            eprintln!("ade: {}: {message}", self.error.code);
            if let Some(preview) = self.error.details.get("preview") {
                eprint!("{}", sprints::preview_text(preview));
            }
            if let Some(items) = self
                .error
                .details
                .get("items")
                .and_then(serde_json::Value::as_array)
            {
                for item in items {
                    if let Some(name) = item["name"].as_str() {
                        eprintln!("  {name}");
                    }
                }
            }
            if let Some(at) = self
                .error
                .details
                .get("retry_at")
                .and_then(serde_json::Value::as_str)
            {
                eprintln!("retry_at: {at}");
            } else if let Some(at) = self
                .error
                .details
                .get("resets_at")
                .and_then(serde_json::Value::as_str)
            {
                let local = chrono::DateTime::parse_from_rfc3339(at)
                    .map(|stamp| stamp.with_timezone(&chrono::Local).to_rfc3339())
                    .unwrap_or_else(|_| at.to_owned());
                eprintln!("resets_at: {local}");
            }
            for line in repeat::lines(&self.error.details) {
                eprintln!("{line}");
            }
            for (reference, commit) in compared(&self.error.details) {
                eprintln!("  not in {reference} at {commit}");
            }
            if let Some(id) = self
                .error
                .details
                .get("op_id")
                .and_then(serde_json::Value::as_str)
            {
                eprintln!("op_id: {id}");
            }
            eprintln!("{}", self.hint);
        }
    }
}

/// The refs a refused removal looked for the commit in (`checked`), each with its own commit.
fn compared(details: &JsonObject) -> impl Iterator<Item = (&str, &str)> {
    details
        .get("checked")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| Some((item["ref"].as_str()?, item["commit"].as_str()?)))
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, io::Write as _};

    use super::Args;

    /// The commands a text names: each one stands between backticks and starts with `ade `.
    fn commands(source: &str) -> Vec<&str> {
        source
            .lines()
            .filter(|line| !line.starts_with("//"))
            .flat_map(|line| line.split('`').skip(1).step_by(2))
            .filter_map(|quoted| quoted.strip_prefix("ade "))
            .collect()
    }

    /// Runs `line` through the parser of the command line, a word in capitals as a value.
    fn parses(line: &str, file: &str) -> Result<(), String> {
        let words = line
            .split_whitespace()
            .map(|word| {
                OsString::from(match word {
                    "FILE" => file,
                    "ID" => "01a254bc-f780-7001-8001-5eed00000001",
                    "CLIENT" => "claude_code",
                    _ => word,
                })
            })
            .collect();
        Args::parse(words, false)
            .map(|_| ())
            .map_err(|failure| failure.error.message)
    }

    #[test]
    fn every_command_of_the_introductions_exists() {
        // The findings of a review are a JSON array, and any other file may hold one too.
        let mut file = tempfile::NamedTempFile::new().expect("a file for FILE");
        file.write_all(b"[]").expect("its content");
        let file = file.path().to_str().expect("a UTF-8 path");
        for (language, source) in [
            (
                "en",
                include_str!("../../../../ui/src/i18n/introductions/en.json"),
            ),
            (
                "ru",
                include_str!("../../../../ui/src/i18n/introductions/ru.ts"),
            ),
        ] {
            let commands = commands(source);
            for family in ["task", "role", "mail", "proposal", "decision", "review"] {
                assert!(
                    commands.iter().any(|line| line.starts_with(family)),
                    "{language}: no {family} command found"
                );
            }
            for line in commands {
                if let Err(message) = parses(line, file) {
                    panic!("{language}: ade {line}: {message}");
                }
            }
        }
        // A command, an action or a flag under another name turns the check red.
        for renamed in [
            "tasks list",
            "task finish KEY --ready --summary TEXT",
            "mail send --to ROLE --file FILE",
        ] {
            assert!(parses(renamed, file).is_err(), "ade {renamed}");
        }
    }

    /// Event: a start of an agent that already runs, as after adehq started it first. The answer
    /// says so, and not that something went wrong.
    #[test]
    fn a_second_start_of_a_running_agent_says_that_it_runs() {
        let refused = serde_json::from_value(serde_json::json!({
            "code": "role_running", "message": "The role is still running",
            "retryable": false, "admitted": false, "details": {},
        }));
        let failure = super::Failure::wire(refused.expect("an error of the core"));
        assert_eq!(failure.exit, 1);
        assert_eq!(
            failure.hint,
            "The agent already runs, and nothing else was started: ade role show KEY shows it."
        );
    }

    #[test]
    fn rpm_overlay_installs_the_staged_cli_launcher() {
        let overlay: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../app/src-tauri/tauri.rpm.conf.json"
        ))
        .expect("valid RPM overlay JSON");
        assert_eq!(
            overlay["bundle"]["linux"]["rpm"]["files"]["/usr/bin/ade"],
            "binaries/ade"
        );

        let script = include_str!("../../../../scripts/bundle-linux.sh");
        for line in [
            "staged=app/src-tauri/binaries",
            r#"ade_launcher > "$staged/ade""#,
            r#"chmod 0755 "$staged/ade""#,
        ] {
            assert!(
                script.lines().any(|actual| actual.trim() == line),
                "missing launcher staging step: {line}"
            );
        }
    }
}
