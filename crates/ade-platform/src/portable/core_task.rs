//! The core's Task Scheduler task as text (contract 3.3): the XML `schtasks` registers and the few
//! facts read back from it. No `cfg` here, so its rules are unit-tested on Linux.

use crate::error::PlatformError;

/// The template has no comment of its own, because `schtasks` gets the file as it is. `Priority` 5 is
/// there because the default, 7, runs the core and every agent it starts below normal priority.
const TEMPLATE: &str = include_str!("../windows/core-task.xml.in");
/// Raised when the template changes, so an installed task of an older form is registered again.
const FORM: u32 = 1;

/// The most characters a `Run` value may hold (3.3, "Start at login").
pub const RUN_VALUE_MAX: usize = 260;

/// The task to register: the core, its arguments, its user, and whether it starts at login.
#[derive(Clone, Copy, Debug)]
pub struct CoreTask<'a> {
    pub core_exe: &'a str,
    /// The command line after the program, already quoted.
    pub arguments: &'a str,
    pub user_sid: &'a str,
    pub at_login: bool,
}

impl CoreTask<'_> {
    pub fn xml(&self) -> Result<String, PlatformError> {
        let trigger = if self.at_login {
            // Naming the user keeps this from being a trigger for everyone who logs on.
            format!(
                "<Triggers>\n    <LogonTrigger>\n      <Enabled>true</Enabled>\n      \
                 <UserId>{}</UserId>\n    </LogonTrigger>\n  </Triggers>",
                self.user_sid
            )
        } else {
            "<Triggers />".to_owned()
        };
        Ok(TEMPLATE
            .replace("@TRIGGERS@", &trigger)
            .replace("@USER_SID@", self.user_sid)
            .replace("@SOURCE@", &source(self.core_exe, self.arguments))
            .replace("@ARGUMENTS@", &escaped(self.arguments)?)
            .replace("@CORE_EXE@", &escaped(self.core_exe)?))
    }
}

/// UTF-16LE with a byte-order mark, as the template's declaration says and `schtasks` reads it.
pub fn file_bytes(xml: &str) -> Vec<u8> {
    std::iter::once(0xfeff)
        .chain(xml.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn escaped(text: &str) -> Result<String, PlatformError> {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if c.is_control() => {
                return Err(PlatformError::InvalidInput {
                    what: "core task",
                    reason: "the core's command line holds a control character".into(),
                });
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

/// What the task was made from, in plain ASCII without XML's own characters: `schtasks` prints a
/// task in the console's code page, which loses other letters, so the path itself is never compared.
pub fn source(core_exe: &str, arguments: &str) -> String {
    let mut out = format!("adehq core {FORM}: ");
    for c in core_exe.chars().chain(" ".chars()).chain(arguments.chars()) {
        if c.is_ascii_alphanumeric() || r" :\/._-".contains(c) {
            out.push(c);
        } else {
            out.push_str(&format!("{{{:x}}}", u32::from(c)));
        }
    }
    out
}

/// A registered task as `schtasks /query /xml` prints it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredTask {
    /// `source()` of what it starts; None in a task ADE did not write.
    pub source: Option<String>,
    /// Holds a login trigger, enabled or not.
    pub login_trigger: bool,
    /// Starts at login: the trigger and the task are both enabled.
    pub at_login: bool,
}

impl RegisteredTask {
    /// Reads only ASCII tags, which every console code page and UTF-16 without its zero bytes keep.
    pub fn read(output: &[u8]) -> RegisteredTask {
        let kept: Vec<u8> = output.iter().copied().filter(|&byte| byte != 0).collect();
        let text = String::from_utf8_lossy(&kept);
        let settings = between(&text, "<Settings>", "</Settings>").unwrap_or_default();
        let login_trigger = text.contains("<LogonTrigger");
        let trigger = between(&text, "<LogonTrigger", "</LogonTrigger>").unwrap_or_default();
        const OFF: &str = "<Enabled>false</Enabled>";
        RegisteredTask {
            source: between(&text, "<Source>", "</Source>").map(str::to_owned),
            login_trigger,
            at_login: login_trigger && !trigger.contains(OFF) && !settings.contains(OFF),
        }
    }
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(open)?;
    rest.split_once(close).map(|(inside, _)| inside)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\Имя Фамилия\AppData\Local\ADE & Co\ade-core.exe";

    fn task(at_login: bool) -> CoreTask<'static> {
        CoreTask {
            core_exe: EXE,
            arguments: "--service",
            user_sid: "S-1-5-21-1-2-3-1001",
            at_login,
        }
    }

    #[test]
    fn a_path_with_spaces_and_cyrillic_is_written_whole() {
        let xml = task(false).xml().unwrap();
        assert!(xml.contains(
            r"<Command>C:\Users\Имя Фамилия\AppData\Local\ADE &amp; Co\ade-core.exe</Command>"
        ));
        assert!(xml.contains("<Arguments>--service</Arguments>"));
        assert!(!xml.contains('@'), "every placeholder is filled: {xml}");
        let bytes = file_bytes(&xml);
        assert_eq!(bytes[..2], [0xff, 0xfe]);
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        assert_eq!(String::from_utf16(&units).unwrap(), xml);
        assert!(
            CoreTask {
                core_exe: "C:\\a\nb.exe",
                ..task(false)
            }
            .xml()
            .is_err()
        );
    }

    #[test]
    fn the_task_has_no_limits_and_a_login_trigger_only_when_asked() {
        let off = task(false).xml().unwrap();
        for setting in [
            "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
            "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
            "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
            "<Priority>5</Priority>",
            "<RunLevel>LeastPrivilege</RunLevel>",
        ] {
            assert!(off.contains(setting), "{setting}");
        }
        assert!(!off.contains("LogonTrigger"));
        let on = task(true).xml().unwrap();
        let trigger = between(&on, "<LogonTrigger>", "</LogonTrigger>").unwrap();
        assert!(trigger.contains("<UserId>S-1-5-21-1-2-3-1001</UserId>"));
    }

    /// The output in a code page without Cyrillic, and as UTF-16.
    #[test]
    fn a_registered_task_is_recognized_whatever_the_code_page() {
        for at_login in [false, true] {
            let xml = task(at_login).xml().unwrap();
            let oem: Vec<u8> = xml
                .chars()
                .map(|c| u8::try_from(c).unwrap_or(b'?'))
                .collect();
            for output in [oem, file_bytes(&xml)] {
                let read = RegisteredTask::read(&output);
                assert_eq!(read.source, Some(source(EXE, "--service")));
                assert_eq!((read.login_trigger, read.at_login), (at_login, at_login));
            }
        }
    }

    #[test]
    fn two_paths_never_share_a_source() {
        assert!(source(EXE, "--service").is_ascii());
        assert_ne!(
            source(r"C:\Имя\a.exe", "--service"),
            source(r"C:\Имр\a.exe", "--service")
        );
        assert_ne!(source(r"C:\{418}\a.exe", ""), source(r"C:\И\a.exe", ""));
    }

    #[test]
    fn a_task_or_trigger_the_user_switched_off_does_not_start_at_login() {
        let on = task(true).xml().unwrap();
        let trigger_off = on.replacen("<Enabled>true", "<Enabled>false", 1);
        let (head, settings) = on.split_once("<Settings>").unwrap();
        let task_off = format!(
            "{head}<Settings>{}",
            settings.replace("<Enabled>true", "<Enabled>false")
        );
        for xml in [trigger_off, task_off] {
            let read = RegisteredTask::read(xml.as_bytes());
            assert_eq!((read.login_trigger, read.at_login), (true, false));
        }
        assert_eq!(RegisteredTask::read(b"<Task></Task>").source, None);
    }
}
