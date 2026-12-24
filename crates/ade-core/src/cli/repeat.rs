//! A return that did not say what it left out is refused (strictness.md 6). The agent gets its own
//! command back in both forms, quoted for the shell it will run in.

use std::ffi::OsString;

use serde_json::{Value, json};

use super::Failure;

const ALL_DONE: &str = "--all-done";
const NOT_DONE: &str = "--not-done";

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

    fn quote(self, arg: &str) -> String {
        let bare = |c: char| {
            c.is_ascii_alphanumeric() || "_-./:".contains(c) || (c == '\\' && self != Self::Posix)
        };
        if !arg.is_empty() && arg.chars().all(bare) {
            return arg.into();
        }
        match self {
            Self::Posix => format!("'{}'", arg.replace('\'', r"'\''")),
            Self::Cmd => {
                let line = arg.replace("\r\n", " ").replace(['\r', '\n'], " ");
                let quoted = format!("\"{}\"", argv(&line));
                if !line.contains(['"', '%']) {
                    return quoted;
                }
                // Inside cmd's own quotes neither can be written, so none are opened.
                let mut escaped = String::new();
                for c in quoted.chars() {
                    if "\"%^&|<>()!".contains(c) {
                        escaped.push('^');
                    }
                    escaped.push(c);
                }
                escaped
            }
            // Windows PowerShell 5.1 passes a quote on only behind a backslash. A later one passes
            // the backslash too, which stays readable.
            Self::PowerShell => {
                let mut quoted = String::from("'");
                for c in argv(arg).chars() {
                    // It takes the typographic ones for a quote as well.
                    if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
                        quoted.push(c);
                    }
                    quoted.push(c);
                }
                quoted.push('\'');
                quoted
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

fn command(shell: Dialect, args: &[&str], answer: &str) -> String {
    let mut line = String::from("ade ");
    for arg in args {
        line.push_str(&shell.quote(arg));
        line.push(' ');
    }
    line + answer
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

/// Adds the two commands when `raw`, the arguments of this run, had no answer.
pub(super) fn offer(failure: &mut Failure, raw: &[OsString]) {
    let details = &mut failure.error.details;
    if failure.error.code != "invalid_argument"
        || details.get("pointer").and_then(Value::as_str) != Some("/args/not_done")
        || raw.iter().any(|arg| arg == ALL_DONE || arg == NOT_DONE)
    {
        return;
    }
    // The run has read them, so they are UTF-8.
    let args: Vec<_> = raw.iter().filter_map(|arg| arg.to_str()).collect();
    let again: Vec<_> = shells()
        .iter()
        .map(|shell| {
            json!({
                "shell": shell.name(),
                "all_done": command(*shell, &args, ALL_DONE),
                "not_done": command(*shell, &args, &format!("{NOT_DONE} \"<what>: <why>\"")),
            })
        })
        .collect();
    details.insert("run_again".into(), again.into());
    failure.error.message = format!(
        "Nothing was handed in: say what this return leaves out, {NOT_DONE} \"<what>: <why>\" for \
         each thing, or {ALL_DONE}. Run one of these"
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
            let commands = ["all_done", "not_done"]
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

    use super::{Dialect, command, lines, offer};
    use crate::cli::Failure;

    /// What an agent writes: quotes of both kinds, a colon, a variable of each shell, a path.
    const ARGS: &[&str] = &[
        "task",
        "return",
        "SHOP-12",
        "--ready",
        "--summary",
        "Paging: \"next\" isn't there at 50% of $HOME, %PATH% & more",
        "--report",
        r"C:\my work\",
    ];

    #[test]
    fn a_command_comes_back_as_its_shell_reads_it() {
        for (shell, expected) in [
            // zsh, bash and sh.
            (
                Dialect::Posix,
                r#"ade task return SHOP-12 --ready --summary 'Paging: "next" isn'\''t there at 50% of $HOME, %PATH% & more' --report 'C:\my work\' --all-done"#,
            ),
            (
                Dialect::Cmd,
                r#"ade task return SHOP-12 --ready --summary ^"Paging: \^"next\^" isn't there at 50^% of $HOME, ^%PATH^% ^& more^" --report "C:\my work\\" --all-done"#,
            ),
            (
                Dialect::PowerShell,
                r#"ade task return SHOP-12 --ready --summary 'Paging: \"next\" isn''t there at 50% of $HOME, %PATH% & more' --report 'C:\my work\\' --all-done"#,
            ),
        ] {
            assert_eq!(command(shell, ARGS, "--all-done"), expected, "{shell:?}");
        }
    }

    #[test]
    fn more_than_one_line_stays_one_argument() {
        let text = "one\r\ntwo";
        assert_eq!(Dialect::Posix.quote(text), "'one\r\ntwo'");
        assert_eq!(Dialect::PowerShell.quote(text), "'one\r\ntwo'");
        // cmd ends a command at a line break, whatever stands around it.
        assert_eq!(Dialect::Cmd.quote(text), "\"one two\"");
        assert_eq!(
            Dialect::PowerShell.quote("it\u{2019}s"),
            "'it\u{2019}\u{2019}s'"
        );
    }

    fn refused(pointer: &str) -> Failure {
        let mut failure = Failure::new(1, "invalid_argument", "Refused", "Check");
        failure
            .error
            .details
            .insert("pointer".into(), json!(pointer));
        failure
    }

    #[test]
    fn only_a_missing_answer_brings_the_command_back() {
        const ANSWERED: &[&str] = &["task", "return", "--not-done", "x"];
        let raw = |args: &[&str]| args.iter().map(OsString::from).collect::<Vec<_>>();
        let mut failure = refused("/args/not_done");
        offer(&mut failure, &raw(ARGS));
        let printed = lines(&failure.error.details);
        assert!(printed.iter().any(|line| line.ends_with(" --all-done")));
        assert!(
            printed
                .iter()
                .any(|line| line.ends_with(" --not-done \"<what>: <why>\""))
        );
        for (pointer, args) in [("/args/summary", ARGS), ("/args/not_done", ANSWERED)] {
            let mut failure = refused(pointer);
            offer(&mut failure, &raw(args));
            assert!(lines(&failure.error.details).is_empty(), "{pointer}");
            assert_eq!(failure.error.message, "Refused");
        }
    }
}
