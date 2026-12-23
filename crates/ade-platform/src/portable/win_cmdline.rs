//! Windows command-line quoting by the Microsoft C runtime rules, and the `cmd.exe` rule for
//! `.cmd` and `.bat` programs (contract 1.5). Card W1. It works on UTF-16 units, so these rules
//! and their unit tests build and run on Linux too.

use crate::error::PlatformError;

/// The most UTF-16 units `CreateProcessW` takes in a command line, its terminating NUL included
/// ([CreateProcessW](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessw)).
pub const MAX_COMMAND_LINE: usize = 32_767;

const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;
const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;

/// What `CreateProcessW` receives for one launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandLine {
    /// `lpApplicationName`: the program itself, or `cmd.exe` for a batch file. No NUL.
    pub application: Vec<u16>,
    /// `lpCommandLine`, without its terminating NUL.
    pub line: Vec<u16>,
}

/// Whether Windows runs `program` through `cmd.exe`: its extension, after the trailing dots and
/// spaces Windows ignores, is `.bat` or `.cmd` in any case.
pub fn is_batch(program: &[u16]) -> bool {
    let mut end = program.len();
    while end > 0 && matches!(program[end - 1], 0x2e | 0x20) {
        end -= 1;
    }
    let name = &program[..end];
    if name.len() < 4 || name[name.len() - 4] != u16::from(b'.') {
        return false;
    }
    let ext: Vec<u16> = name[name.len() - 3..]
        .iter()
        .map(|&unit| {
            if (u16::from(b'A')..=u16::from(b'Z')).contains(&unit) {
                unit + 32
            } else {
                unit
            }
        })
        .collect();
    ext == "bat".encode_utf16().collect::<Vec<_>>()
        || ext == "cmd".encode_utf16().collect::<Vec<_>>()
}

fn invalid(reason: &str) -> PlatformError {
    PlatformError::InvalidInput {
        what: "launch arguments",
        reason: reason.into(),
    }
}

/// The command line for `program` (an absolute path) and `args`. A `.cmd` or `.bat` program runs as
/// `cmd_exe /d /s /c "<line>"`; an argument `cmd.exe` would expand or split (`"`, `%`, `!`, a line
/// break) gives `InvalidInput` instead of a guess, the rule Rust adopted after CVE-2024-24576.
pub fn command_line(
    program: &[u16],
    args: &[&[u16]],
    cmd_exe: &[u16],
) -> Result<CommandLine, PlatformError> {
    if program.is_empty() || program.contains(&0) || program.contains(&QUOTE) {
        return Err(invalid(
            "the program path is empty or holds a NUL or a quote",
        ));
    }
    if args.iter().any(|arg| arg.contains(&0)) {
        return Err(invalid("an argument holds a NUL"));
    }
    let result = if is_batch(program) {
        batch_line(program, args, cmd_exe)?
    } else {
        let mut line = Vec::new();
        line.push(QUOTE);
        line.extend_from_slice(program);
        line.push(QUOTE);
        for arg in args {
            line.push(SPACE);
            append_arg(&mut line, arg);
        }
        CommandLine {
            application: program.to_vec(),
            line,
        }
    };
    if result.line.len() >= MAX_COMMAND_LINE {
        return Err(invalid("the command line is longer than Windows allows"));
    }
    Ok(result)
}

/// `args` as they follow the program in a command line, for a place that keeps the two apart.
pub fn arguments(args: &[&[u16]]) -> Vec<u16> {
    let mut line = Vec::new();
    for (index, arg) in args.iter().enumerate() {
        if index != 0 {
            line.push(SPACE);
        }
        append_arg(&mut line, arg);
    }
    line
}

/// One argument by the C runtime's rules: quoted when empty or holding a space or tab; a quote is
/// escaped with a backslash, and the backslashes before a quote are doubled.
fn append_arg(line: &mut Vec<u16>, arg: &[u16]) {
    let quote = arg.is_empty() || arg.iter().any(|&unit| unit == SPACE || unit == TAB);
    if quote {
        line.push(QUOTE);
    }
    let mut backslashes = 0usize;
    for &unit in arg {
        if unit == BACKSLASH {
            backslashes += 1;
        } else {
            if unit == QUOTE {
                line.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
            }
            backslashes = 0;
        }
        line.push(unit);
    }
    if quote {
        line.extend(std::iter::repeat_n(BACKSLASH, backslashes));
        line.push(QUOTE);
    }
}

/// Characters `cmd.exe` leaves alone outside quotes; anything else in an argument is quoted.
fn batch_safe(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(|c| {
        c.is_ascii_alphanumeric()
            || "#$*+-./:?@\\_".contains(c)
            || (!c.is_ascii() && !c.is_control())
    })
}

/// Characters `cmd.exe` expands or splits on even inside quotes.
fn batch_refused(unit: u16) -> bool {
    matches!(unit, 0x22 | 0x25 | 0x21 | 0x0a | 0x0d)
}

fn batch_line(
    program: &[u16],
    args: &[&[u16]],
    cmd_exe: &[u16],
) -> Result<CommandLine, PlatformError> {
    if cmd_exe.is_empty() || cmd_exe.contains(&0) || cmd_exe.contains(&QUOTE) {
        return Err(invalid("the command interpreter path is unusable"));
    }
    if program.iter().copied().any(batch_refused) || program.last() == Some(&BACKSLASH) {
        return Err(invalid(
            "the batch file's path holds a character cmd.exe would expand",
        ));
    }
    let mut line = Vec::new();
    line.push(QUOTE);
    line.extend_from_slice(cmd_exe);
    line.push(QUOTE);
    line.extend(" /d /s /c \"".encode_utf16());
    line.push(QUOTE);
    line.extend_from_slice(program);
    line.push(QUOTE);
    for arg in args {
        if arg.iter().copied().any(batch_refused) {
            return Err(invalid(
                "an argument of a batch file holds a quote, %, ! or a line break",
            ));
        }
        line.push(SPACE);
        let quote = arg.is_empty()
            || arg.last() == Some(&BACKSLASH)
            || !arg.iter().copied().all(batch_safe);
        if quote {
            line.push(QUOTE);
        }
        line.extend_from_slice(arg);
        if quote {
            // A batch file that passes %* on reads `\"` as an escaped quote: double the trailing
            // backslashes so the closing quote stays one.
            let trailing = arg
                .iter()
                .rev()
                .take_while(|&&unit| unit == BACKSLASH)
                .count();
            line.extend(std::iter::repeat_n(BACKSLASH, trailing));
            line.push(QUOTE);
        }
    }
    line.push(QUOTE);
    Ok(CommandLine {
        application: cmd_exe.to_vec(),
        line,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn line(program: &str, args: &[&str]) -> Result<String, String> {
        let args: Vec<Vec<u16>> = args.iter().map(|arg| w(arg)).collect();
        let refs: Vec<&[u16]> = args.iter().map(Vec::as_slice).collect();
        command_line(&w(program), &refs, &w(r"C:\Windows\system32\cmd.exe"))
            .map(|cmd| String::from_utf16(&cmd.line).expect("UTF-16"))
            .map_err(|error| error.code().to_owned())
    }

    #[test]
    fn arguments_alone_read_as_they_do_after_a_program() {
        let given = ["--service", "--root", r"C:\с пробелом\", ""];
        let args: Vec<Vec<u16>> = given.iter().map(|arg| w(arg)).collect();
        let refs: Vec<&[u16]> = args.iter().map(Vec::as_slice).collect();
        let joined = String::from_utf16(&arguments(&refs)).expect("UTF-16");
        assert_eq!(crt_split(&format!("\"a.exe\" {joined}")), given);
    }

    /// Splits a command line as the Microsoft C runtime does for argv[1..] (the 2008 rules).
    fn crt_split(line: &str) -> Vec<String> {
        let mut chars = line.chars().peekable();
        // argv[0]: up to the closing quote, backslashes literal.
        assert_eq!(chars.next(), Some('"'));
        for c in chars.by_ref() {
            if c == '"' {
                break;
            }
        }
        let mut args = Vec::new();
        loop {
            while chars.peek().is_some_and(|c| *c == ' ' || *c == '\t') {
                chars.next();
            }
            if chars.peek().is_none() {
                return args;
            }
            let mut arg = String::new();
            let mut quoted = false;
            loop {
                let mut backslashes = 0;
                while chars.peek() == Some(&'\\') {
                    chars.next();
                    backslashes += 1;
                }
                match chars.peek().copied() {
                    Some('"') => {
                        arg.extend(std::iter::repeat_n('\\', backslashes / 2));
                        chars.next();
                        if backslashes % 2 == 1 {
                            arg.push('"');
                        } else if quoted && chars.peek() == Some(&'"') {
                            chars.next();
                            arg.push('"');
                        } else {
                            quoted = !quoted;
                        }
                    }
                    other => {
                        arg.extend(std::iter::repeat_n('\\', backslashes));
                        match other {
                            None => break,
                            Some(c) if !quoted && (c == ' ' || c == '\t') => break,
                            Some(c) => {
                                arg.push(c);
                                chars.next();
                            }
                        }
                    }
                }
            }
            args.push(arg);
        }
    }

    #[test]
    fn crt_quoting_round_trips() {
        let cases: &[&[&str]] = &[
            &["plain"],
            &[""],
            &["two words", "tab\there"],
            &[r#"a"b"#, r#"\"#, r#"trailing\"#, r#"trailing space\ "#],
            &[r#"C:\dir with space\"#, r#"\\server\share"#, r#"x\\"y"#],
            &["кириллица", "emoji 🙂", "%PATH%", "a&b|c<d>e^f"],
        ];
        for args in cases {
            let line = line(r"C:\Program Files\ade\ade-core.exe", args).expect("quoted");
            assert!(line.starts_with(r#""C:\Program Files\ade\ade-core.exe""#));
            assert_eq!(crt_split(&line), *args, "{line}");
        }
    }

    #[test]
    fn crt_quoting_exact_forms() {
        assert_eq!(line(r"C:\a.exe", &[]).unwrap(), r#""C:\a.exe""#);
        assert_eq!(
            line(r"C:\a.exe", &["", "x y", r#"q"q"#, r#"z\"#]).unwrap(),
            r#""C:\a.exe" "" "x y" q\"q z\"#
        );
        assert_eq!(
            line(r"C:\a.exe", &[r"d d\"]).unwrap(),
            r#""C:\a.exe" "d d\\""#
        );
    }

    #[test]
    fn refuses_nul_and_quoted_programs() {
        assert_eq!(line(r"C:\a.exe", &["a\0b"]).unwrap_err(), "invalid_input");
        assert_eq!(line("C:\\a\"b.exe", &[]).unwrap_err(), "invalid_input");
        assert_eq!(line("", &[]).unwrap_err(), "invalid_input");
        let long = "x".repeat(MAX_COMMAND_LINE);
        assert_eq!(line(r"C:\a.exe", &[&long]).unwrap_err(), "invalid_input");
    }

    #[test]
    fn batch_files_run_through_cmd() {
        for program in [
            r"C:\npm\claude.cmd",
            r"C:\x\RUN.BAT",
            r"C:\x\run.bat. .",
            r"C:\x\y.Cmd",
        ] {
            assert!(is_batch(&w(program)), "{program}");
        }
        for program in [r"C:\x\cmd", r"C:\x\a.exe", r"C:\x\a.cmdx", r"C:\x\abat"] {
            assert!(!is_batch(&w(program)), "{program}");
        }
        let args: Vec<Vec<u16>> = ["--flag", "two words", "", r"C:\dir\", "a&b"]
            .iter()
            .map(|arg| w(arg))
            .collect();
        let refs: Vec<&[u16]> = args.iter().map(Vec::as_slice).collect();
        let cmd = command_line(
            &w(r"C:\npm\claude.cmd"),
            &refs,
            &w(r"C:\Windows\system32\cmd.exe"),
        )
        .expect("batch line");
        assert_eq!(
            String::from_utf16(&cmd.application).unwrap(),
            r"C:\Windows\system32\cmd.exe"
        );
        assert_eq!(
            String::from_utf16(&cmd.line).unwrap(),
            r#""C:\Windows\system32\cmd.exe" /d /s /c ""C:\npm\claude.cmd" --flag "two words" "" "C:\dir\\" "a&b"""#
        );
    }

    #[test]
    fn batch_refuses_what_cmd_would_expand() {
        for bad in [r#"say "hi""#, "%PATH%", "wow!", "line\nbreak", "cr\r"] {
            assert_eq!(
                line(r"C:\npm\claude.cmd", &[bad]).unwrap_err(),
                "invalid_input",
                "{bad:?}"
            );
        }
        assert_eq!(line(r"C:\100%\x.cmd", &[]).unwrap_err(), "invalid_input");
    }
}
