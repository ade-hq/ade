//! A return that did not say what it left out is refused (strictness.md 6). The agent gets its own
//! command back in both forms, quoted for the shell it will run in, or one sentence when that shell
//! would not give back exactly the same arguments. A command that waits for the owner is quoted the
//! same way, for the letter that reaches its role (control.md 5.2).

use std::ffi::OsString;

use serde_json::{Value, json};

use super::{Args, Command, Failure};

const ALL_DONE: &str = "--all-done";
const NOT_DONE: &str = "--not-done";
/// The most of a command that a letter quotes.
const QUOTED_MAX: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dialect {
    Posix,
    Cmd,
    PowerShell,
}

impl Dialect {
    fn name(self) -> &'static str {
        match self {
            Self::Posix => "sh",
            Self::Cmd => "cmd",
            Self::PowerShell => "powershell",
        }
    }

    /// `None`: no form is sure to give this argument back as it is.
    fn quote(self, arg: &str) -> Option<String> {
        let bare = |c: char| {
            c.is_ascii_alphanumeric() || "_-./:".contains(c) || (c == '\\' && self != Self::Posix)
        };
        // PowerShell cuts a bare `-a.b` in two.
        let cut = self == Self::PowerShell && arg.starts_with('-') && arg.contains(['.', ':']);
        if !arg.is_empty() && !cut && arg.chars().all(bare) {
            return Some(arg.into());
        }
        match self {
            Self::Posix => Some(format!("'{}'", arg.replace('\'', r"'\''"))),
            // A line break ends the command, and a `%` can name a variable inside quotes too.
            Self::Cmd if arg.contains(['\r', '\n', '%']) => None,
            Self::Cmd => {
                let quoted = format!("\"{}\"", argv(arg));
                if !arg.contains('"') {
                    return Some(quoted);
                }
                // Inside cmd's own quotes it cannot be written, so none are opened.
                let mut escaped = String::new();
                for c in quoted.chars() {
                    if "\"^&|<>()!".contains(c) {
                        escaped.push('^');
                    }
                    escaped.push(c);
                }
                Some(escaped)
            }
            // Before 7.3 a `"` needs a backslash, which a later one passes on, and an empty argument
            // is dropped. A `\` at the end meets the quote that PowerShell puts around a space.
            Self::PowerShell
                if arg.is_empty()
                    || arg.contains('"')
                    || (arg.ends_with('\\') && arg.contains(char::is_whitespace)) =>
            {
                None
            }
            Self::PowerShell => {
                let mut quoted = String::from("'");
                for c in arg.chars() {
                    // It takes the typographic ones for a quote as well.
                    if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
                        quoted.push(c);
                    }
                    quoted.push(c);
                }
                quoted.push('\'');
                Some(quoted)
            }
        }
    }
}

/// What a Windows program needs inside `"..."` to read `arg` again.
fn argv(arg: &str) -> String {
    let mut escaped = String::new();
    let mut backslashes = 0;
    for c in arg.chars() {
        if c == '"' {
            escaped.push_str(&"\\".repeat(backslashes + 1));
        }
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        escaped.push(c);
    }
    escaped.push_str(&"\\".repeat(backslashes));
    escaped
}

fn command(shell: Dialect, args: &[&str], answer: &str) -> Option<String> {
    let mut line = String::from("ade ");
    for arg in args {
        line.push_str(&shell.quote(arg)?);
        line.push(' ');
    }
    Some(line + answer)
}

fn shells() -> &'static [Dialect] {
    // Git Bash sets it for everything it starts.
    if ade_platform::host_os() == ade_platform::HostOs::Windows
        && std::env::var_os("MSYSTEM").is_none()
    {
        &[Dialect::PowerShell, Dialect::Cmd]
    } else {
        &[Dialect::Posix]
    }
}

/// This run's command, a line for each shell it may be run in. A cut one ends in `…`. None: a
/// shell here would not give it back as it is, or it holds a secret of the environment.
pub(super) fn again(raw: &[OsString]) -> Option<String> {
    again_in(shells(), raw, &environment_secrets())
}

fn environment_secrets() -> Vec<String> {
    std::env::vars_os()
        .filter_map(|(name, value)| {
            let name = name.into_string().ok()?.to_ascii_uppercase();
            ["TOKEN", "SECRET", "KEY", "PASSWORD"]
                .iter()
                .any(|word| name.contains(word))
                .then(|| value.into_string().ok())?
        })
        .collect()
}

fn again_in(shells: &[Dialect], raw: &[OsString], secrets: &[String]) -> Option<String> {
    let args = raw
        .iter()
        .map(|arg| arg.to_str())
        .collect::<Option<Vec<_>>>()?;
    // A shell wrote the value of a variable into the argument, and no letter repeats it.
    let holds = |secret: &String| secret.len() >= 8 && args.iter().any(|arg| arg.contains(secret));
    if secrets.iter().any(holds) {
        return None;
    }
    let lines = shells
        .iter()
        .map(|shell| {
            let line = command(*shell, &args, "")?.trim_end().to_owned();
            Some(if shells.len() > 1 {
                format!("{}: {line}", shell.name())
            } else {
                line
            })
        })
        .collect::<Option<Vec<_>>>()?
        .join("\n");
    Some(if lines.chars().count() <= QUOTED_MAX {
        lines
    } else {
        lines.chars().take(QUOTED_MAX - 1).chain(['…']).collect()
    })
}

/// Says how to answer when `raw`, the arguments of this run, had no answer.
pub(super) fn offer(failure: &mut Failure, raw: &[OsString]) {
    if offer_dispatch(failure, raw) {
        return;
    }
    offer_in(shells(), failure, raw);
}

fn offer_dispatch(failure: &mut Failure, raw: &[OsString]) -> bool {
    let Ok(parsed) = Args::parse(raw.to_vec(), false) else {
        return false;
    };
    if !matches!(&parsed.command, Command::Tasks(task) if task.op == "task.dispatch") {
        return false;
    }
    let details = &mut failure.error.details;
    let resume_only = details.get("resume_only").and_then(Value::as_bool) == Some(true);
    let Some(role) = details.get("resume_role").and_then(Value::as_str) else {
        if details.get("resume_by_owner").and_then(Value::as_bool) == Some(true) {
            failure.hint = if resume_only {
                "Ask the owner to restart the same session to read its outstanding assignment."
            } else {
                "Ask the owner to restart the same session, then repeat the dispatch."
            };
            return true;
        }
        let reason = details.get("reason").and_then(Value::as_str);
        let hint = match (failure.error.code.as_str(), reason) {
            ("not_idle", Some("draft_possible")) => {
                "Send or clear the unsent text in the agent's terminal, then repeat the dispatch."
            }
            ("not_idle", Some("needs_owner")) => {
                "Respond to the open question or approval in the agent's tab, then repeat the dispatch."
            }
            ("not_idle", Some("background_work")) => {
                "Wait for the agent's background work to finish, then repeat the dispatch."
            }
            (
                "account_unusable",
                Some(
                    "at_limit"
                    | "restore_limit"
                    | "vendor_limit_reached"
                    | "ceiling_reached"
                    | "share_reached"
                    | "overflow_maximum_exceeded",
                ),
            ) => {
                "Wait for the account's limit to reset, then repeat the dispatch, or choose another agent."
            }
            ("not_idle", Some("dispatch_unwoken")) => {
                failure.hint = "Choose another agent for this task.";
                return true;
            }
            _ => return false,
        };
        if again_in(shells(), raw, &environment_secrets()).is_some() {
            let args: Vec<_> = raw.iter().filter_map(|arg| arg.to_str()).collect();
            let commands: Vec<_> = shells().iter().filter_map(|shell|
                Some(json!({"shell":shell.name(), "dispatch":command(*shell, &args, "")?.trim_end()}))
            ).collect();
            details.insert("run_again".into(), commands.into());
        }
        failure.hint = hint;
        return true;
    };
    let mut relaunch = Vec::new();
    if let Some(project) = parsed.project.as_deref() {
        relaunch.extend(["--project", project]);
    }
    if let Some(session) = parsed.session.as_deref() {
        relaunch.extend(["--session", session]);
    }
    relaunch.extend(["role", "relaunch", role, "--resume"]);
    let dispatch = (!resume_only && again_in(shells(), raw, &environment_secrets()).is_some())
        .then(|| {
            raw.iter()
                .filter_map(|arg| arg.to_str())
                .collect::<Vec<_>>()
        });
    let again: Option<Vec<_>> = shells().iter().map(|shell| {
        let mut form = json!({"shell":shell.name(), "relaunch":command(*shell, &relaunch, "")?.trim_end()});
        if let Some(dispatch) = &dispatch {
            form["dispatch"] = command(*shell, dispatch, "")?.trim_end().into();
        }
        Some(form)
    }).collect();
    if let Some(again) = again {
        details.insert("run_again".into(), again.into());
    }
    failure.hint = if resume_only {
        "Restart the same session to read its outstanding assignment."
    } else {
        "Restart the same session, then repeat the dispatch."
    };
    true
}

/// The two commands for each of `shells`, or none when one of them would change an argument.
fn offer_in(shells: &[Dialect], failure: &mut Failure, raw: &[OsString]) {
    let details = &mut failure.error.details;
    if failure.error.code != "invalid_argument"
        || details.get("pointer").and_then(Value::as_str) != Some("/args/not_done")
        || raw.iter().any(|arg| arg == ALL_DONE || arg == NOT_DONE)
    {
        return;
    }
    // The run has read them, so they are UTF-8.
    let args: Vec<_> = raw.iter().filter_map(|arg| arg.to_str()).collect();
    let again: Option<Vec<_>> = shells
        .iter()
        .map(|shell| {
            Some(json!({
                "shell": shell.name(),
                "all_done": command(*shell, &args, ALL_DONE)?,
                "not_done": command(*shell, &args, &format!("{NOT_DONE} \"<what>: <why>\""))?,
            }))
        })
        .collect();
    let next = if let Some(again) = again {
        details.insert("run_again".into(), again.into());
        "Run one of these".to_owned()
    } else {
        format!("Run the same command again with {ALL_DONE} or {NOT_DONE} at its end")
    };
    failure.error.message = format!(
        "Nothing was handed in: say what this return leaves out, {NOT_DONE} \"<what>: <why>\" for \
         each thing, or {ALL_DONE}. {next}"
    );
    failure.hint = "Put your own words in place of <what> and <why>.";
}

/// The commands of a refusal, one in each line.
pub(super) fn lines(details: &crate::wire::JsonObject) -> Vec<String> {
    let again: Vec<_> = details
        .get("run_again")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    again
        .iter()
        .flat_map(|form| {
            let shell = (again.len() > 1)
                .then(|| form["shell"].as_str().map(|shell| format!("{shell}:")))
                .flatten();
            let commands = ["all_done", "not_done", "relaunch", "dispatch"]
                .into_iter()
                .filter_map(move |name| form[name].as_str().map(|line| format!("  {line}")));
            shell.into_iter().chain(commands)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use serde_json::json;

    use super::{Dialect, QUOTED_MAX, again_in, command, lines, offer_in};
    use crate::cli::Failure;

    const EVERY: [Dialect; 3] = [Dialect::Posix, Dialect::Cmd, Dialect::PowerShell];
    /// What an agent writes: an apostrophe, a colon, a variable, a sign of each shell, a path.
    const ARGS: &[&str] = &[
        "task",
        "return",
        "SHOP-12",
        "--ready",
        "--summary",
        "Paging: it isn't there, $HOME & more",
        "--report",
        r"C:\work\report.md",
    ];

    #[test]
    fn a_command_comes_back_as_its_shell_reads_it() {
        for (shell, expected) in [
            // zsh, bash and sh.
            (
                Dialect::Posix,
                r"ade task return SHOP-12 --ready --summary 'Paging: it isn'\''t there, $HOME & more' --report 'C:\work\report.md' --all-done",
            ),
            (
                Dialect::Cmd,
                r#"ade task return SHOP-12 --ready --summary "Paging: it isn't there, $HOME & more" --report C:\work\report.md --all-done"#,
            ),
            (
                Dialect::PowerShell,
                r"ade task return SHOP-12 --ready --summary 'Paging: it isn''t there, $HOME & more' --report C:\work\report.md --all-done",
            ),
        ] {
            assert_eq!(
                command(shell, ARGS, "--all-done").as_deref(),
                Some(expected),
                "{shell:?}"
            );
        }
    }

    #[test]
    fn an_argument_is_written_exactly_or_not_at_all() {
        for (arg, posix, cmd, powershell) in [
            // PowerShell 5.1 and 7.3 want two forms of a quote, so neither is right for both.
            (
                "the \"next\" page",
                Some("'the \"next\" page'"),
                Some(r#"^"the \^"next\^" page^""#),
                None,
            ),
            // cmd ends a command at a line break, whatever stands around it.
            (
                "one\r\ntwo",
                Some("'one\r\ntwo'"),
                None,
                Some("'one\r\ntwo'"),
            ),
            ("one\ntwo", Some("'one\ntwo'"), None, Some("'one\ntwo'")),
            ("in %PATH%", Some("'in %PATH%'"), None, Some("'in %PATH%'")),
            (
                r"C:\my work\",
                Some(r"'C:\my work\'"),
                Some(r#""C:\my work\\""#),
                None,
            ),
            (
                r"C:\R&D\",
                Some(r"'C:\R&D\'"),
                Some(r#""C:\R&D\\""#),
                Some(r"'C:\R&D\'"),
            ),
            ("", Some("''"), Some("\"\""), None),
            ("-1.5", Some("-1.5"), Some("-1.5"), Some("'-1.5'")),
            (
                "it\u{2019}s",
                Some("'it\u{2019}s'"),
                Some("\"it\u{2019}s\""),
                Some("'it\u{2019}\u{2019}s'"),
            ),
        ] {
            let written = EVERY.map(|shell| shell.quote(arg));
            assert_eq!(
                written.each_ref().map(Option::as_deref),
                [posix, cmd, powershell],
                "{arg:?}"
            );
        }
    }

    fn refused(pointer: &str) -> Failure {
        let mut failure = Failure::new(1, "invalid_argument", "Refused", "Check");
        failure
            .error
            .details
            .insert("pointer".into(), json!(pointer));
        failure
    }

    fn raw(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_a_missing_answer_brings_the_command_back() {
        const ANSWERED: &[&str] = &["task", "return", "--not-done", "x"];
        let mut failure = refused("/args/not_done");
        offer_in(&EVERY, &mut failure, &raw(ARGS));
        let printed = lines(&failure.error.details);
        for answer in [" --all-done", " --not-done \"<what>: <why>\""] {
            let commands = printed.iter().filter(|line| line.ends_with(answer));
            assert_eq!(commands.count(), EVERY.len(), "{printed:?}");
        }
        for (pointer, args) in [("/args/summary", ARGS), ("/args/not_done", ANSWERED)] {
            let mut failure = refused(pointer);
            offer_in(&EVERY, &mut failure, &raw(args));
            assert!(lines(&failure.error.details).is_empty(), "{pointer}");
            assert_eq!(failure.error.message, "Refused");
        }
    }

    #[test]
    fn a_waiting_command_is_quoted_whole_or_marked_as_cut_and_never_with_a_secret() {
        let posix = [Dialect::Posix];
        let asked = raw(&["agent", "start", "lead", "--brief", "my brief.md"]);
        assert_eq!(
            again_in(&posix, &asked, &[]).as_deref(),
            Some("ade agent start lead --brief 'my brief.md'")
        );
        let long = "x".repeat(QUOTED_MAX);
        let cut = again_in(&posix, &raw(&["task", "dispatch", "--note", &long]), &[]).unwrap();
        assert_eq!(cut.chars().count(), QUOTED_MAX);
        assert!(cut.ends_with('…'));
        let secrets = ["a-secret-value".to_owned()];
        let held = raw(&["strictness", "set", "--words", "use a-secret-value"]);
        assert_eq!(again_in(&posix, &held, &secrets), None);
    }

    #[test]
    fn a_command_that_would_change_is_not_printed() {
        // Printed for both shells of Windows or for none.
        let windows = [Dialect::PowerShell, Dialect::Cmd];
        for summary in ["the \"next\" page", "one\ntwo"] {
            let mut failure = refused("/args/not_done");
            let args = ["task", "return", "--ready", "--summary", summary];
            offer_in(&windows, &mut failure, &raw(&args));
            assert!(lines(&failure.error.details).is_empty(), "{summary:?}");
            assert_eq!(
                failure.error.message,
                "Nothing was handed in: say what this return leaves out, --not-done \"<what>: <why>\" \
                 for each thing, or --all-done. Run the same command again with --all-done or \
                 --not-done at its end"
            );
        }
    }
}
