//! Whether settings that adehq can read say that a key pays for Claude Code (accounts.md 1.5, rule 11).
//! Then no client is started to learn who is signed in: the answer is known, and the client would run
//! the command that prints the key, also one of an organisation.

use std::{
    ffi::OsStr,
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

use ade_platform::{Environment, HostOs, host_os};
use serde_json::Value;

use super::billing_route::project_ancestors;

/// The method of a sign-in by a command that prints the key.
pub(super) const COMMAND: &str = "api_key_helper";

const LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Settings {
    /// None of them names a key.
    NoKey,
    /// The method by which `claude auth status` names such a sign-in, and the file that names the key.
    Key(&'static str, PathBuf),
    /// This file is there and cannot be read, so nobody knows what it names.
    Unreadable(PathBuf),
}

/// The settings that Claude Code takes for the account in `home`, and for a start in `cwd`.
/// The policies of an organisation in the Windows registry are not read.
pub(super) fn settings(home: &Path, cwd: Option<&Path>, env: &Environment) -> Settings {
    let mut files = organisation(&machine(env));
    if host_os() == HostOs::Macos {
        // A property list. When it is there, it cannot be read here.
        let policy = "/Library/Managed Preferences/com.anthropic.claudecode.plist";
        if !matches!(Path::new(policy).try_exists(), Ok(false)) {
            files.push(Err(policy.into()));
        }
    }
    files.push(Ok(home.join("remote-settings.json")));
    files.push(Ok(home.join("settings.json")));
    for folder in cwd.into_iter().flat_map(project_ancestors) {
        files.push(Ok(folder.join(".claude").join("settings.json")));
        files.push(Ok(folder.join(".claude").join("settings.local.json")));
    }
    judge(files)
}

/// A key settles it, whatever the others say. `Err`: this one cannot be read. Of several such files
/// the first is named.
fn judge(files: Vec<Result<PathBuf, PathBuf>>) -> Settings {
    let mut told = Settings::NoKey;
    for file in files {
        let file = match file {
            Ok(file) => match read(&file) {
                Ok(settings) => {
                    if let Some(method) = settings.as_ref().and_then(key) {
                        return Settings::Key(method, file);
                    }
                    continue;
                }
                Err(()) => file,
            },
            Err(file) => file,
        };
        if told == Settings::NoKey {
            told = Settings::Unreadable(file);
        }
    }
    told
}

fn key(settings: &Value) -> Option<&'static str> {
    let named = |value: &Value| value.as_str().is_some_and(|value| !value.trim().is_empty());
    if named(&settings["apiKeyHelper"]) {
        return Some(COMMAND);
    }
    let mut variables = settings["env"].as_object()?.iter();
    variables
        .any(|(name, value)| name.eq_ignore_ascii_case("ANTHROPIC_API_KEY") && named(value))
        .then_some("api_key")
}

fn machine(env: &Environment) -> PathBuf {
    match host_os() {
        HostOs::Linux => "/etc/claude-code".into(),
        HostOs::Macos => "/Library/Application Support/ClaudeCode".into(),
        HostOs::Windows => {
            let programs = env.get(OsStr::new("ProgramFiles"));
            Path::new(programs.unwrap_or(OsStr::new(r"C:\Program Files"))).join("ClaudeCode")
        }
    }
}

fn organisation(machine: &Path) -> Vec<Result<PathBuf, PathBuf>> {
    let mut files = vec![Ok(machine.join("managed-settings.json"))];
    let folder = machine.join("managed-settings.d");
    match fs::read_dir(&folder) {
        Ok(entries) => files.extend(entries.filter_map(|entry| {
            let Ok(entry) = entry else {
                return Some(Err(folder.clone()));
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            (name.ends_with(".json") && !name.starts_with('.')).then(|| Ok(entry.path()))
        })),
        Err(error) if absent(error.kind()) => {}
        Err(_) => files.push(Err(folder)),
    }
    files
}

fn absent(error: ErrorKind) -> bool {
    matches!(error, ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// `Ok(None)`: there is no such file, or nothing in it.
fn read(path: &Path) -> Result<Option<Value>, ()> {
    match fs::metadata(path) {
        Err(error) if absent(error.kind()) => return Ok(None),
        Ok(file) if file.is_file() => {}
        _ => return Err(()),
    }
    let mut bytes = Vec::new();
    let file = fs::File::open(path).map_err(|_| ())?;
    let length = file.take(LIMIT + 1).read_to_end(&mut bytes);
    if length.map_err(|_| ())? as u64 > LIMIT {
        return Err(());
    }
    let text = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    if text.trim_ascii().is_empty() {
        return Ok(None);
    }
    let settings: Value = serde_json::from_slice(text).map_err(|_| ())?;
    settings.is_object().then_some(Some(settings)).ok_or(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_key_in_any_settings_settles_who_pays_and_unreadable_ones_leave_it_open() {
        let root = tempfile::tempdir().unwrap();
        let (home, work) = (root.path().join("home"), root.path().join("work/deep"));
        let machine = root.path().join("machine");
        for folder in [
            &home,
            &work.join(".claude"),
            &machine.join("managed-settings.d"),
        ] {
            fs::create_dir_all(folder).unwrap();
        }
        let told = || {
            let mut files = organisation(&machine);
            files.push(Ok(home.join("settings.json")));
            files.push(Ok(work.join(".claude").join("settings.local.json")));
            judge(files)
        };
        assert_eq!(told(), Settings::NoKey);

        let helper = json!({"apiKeyHelper": "print a key"}).to_string();
        let variable = json!({"env": {"ANTHROPIC_API_KEY": "made-up"}}).to_string();
        for file in [
            machine.join("managed-settings.json"),
            machine.join("managed-settings.d/10-own.json"),
            home.join("settings.json"),
            work.join(".claude/settings.local.json"),
        ] {
            for (settings, expected) in [
                (
                    helper.as_str(),
                    Settings::Key("api_key_helper", file.clone()),
                ),
                (&variable, Settings::Key("api_key", file.clone())),
                (
                    &format!("\u{feff}{helper}"),
                    Settings::Key("api_key_helper", file.clone()),
                ),
                (
                    r#"{"apiKeyHelper": "", "env": {"ANTHROPIC_API_KEY": ""}}"#,
                    Settings::NoKey,
                ),
                (
                    r#"{"env": {"CLAUDE_CODE_OAUTH_TOKEN": "made-up"}}"#,
                    Settings::NoKey,
                ),
                ("{}", Settings::NoKey),
                ("", Settings::NoKey),
                ("{", Settings::Unreadable(file.clone())),
                ("[]", Settings::Unreadable(file.clone())),
            ] {
                fs::write(&file, settings).unwrap();
                assert_eq!(told(), expected, "{}: {settings}", file.display());
            }
            fs::remove_file(&file).unwrap();
            fs::create_dir(&file).unwrap();
            assert_eq!(
                told(),
                Settings::Unreadable(file.clone()),
                "a folder at {}",
                file.display()
            );
            fs::remove_dir(&file).unwrap();
        }

        // What cannot be read elsewhere changes nothing about a key that is named.
        fs::write(machine.join("managed-settings.json"), "{").unwrap();
        fs::write(home.join("settings.json"), &helper).unwrap();
        let own = home.join("settings.json");
        assert_eq!(told(), Settings::Key("api_key_helper", own));
    }

    #[test]
    fn only_a_missing_file_counts_as_none() {
        assert!(absent(ErrorKind::NotFound) && absent(ErrorKind::NotADirectory));
        assert!(!absent(ErrorKind::PermissionDenied) && !absent(ErrorKind::Other));
    }
}
