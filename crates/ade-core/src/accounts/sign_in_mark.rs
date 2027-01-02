//! Whether the sign-in of Claude Code in an account's folder is still the one that an answer was
//! given for (accounts.md 1.5, rules 8 and 9). A person can sign in outside adehq, and then the
//! answer speaks of a sign-in that is gone.
//!
//! No secret is read: of the files that hold one only their number, size and time count, and of the
//! client's own state only whether it names a key at all.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufReader, ErrorKind},
    path::{Path, PathBuf},
    time::SystemTime,
};

use ade_platform::{FileIdentity, file_identity};
use serde::{Deserialize, de::IgnoredAny};

/// How the sign-in looked at one moment. It lives in memory only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Files {
        files: BTreeMap<PathBuf, Stamp>,
        key: bool,
    },
    /// Something is there and cannot be read, so nobody can say that it is the same.
    Unreadable,
}

/// `file` also tells a file from another one put in its place. Windows gives none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    file: Option<FileIdentity>,
    size: u64,
    changed: Option<SystemTime>,
}

/// The one word of the client's state that counts here. Its value is passed over.
#[derive(Deserialize)]
struct State {
    #[serde(rename = "primaryApiKey")]
    key: Option<IgnoredAny>,
}

impl Mark {
    /// `state` is the file with the client's own state, and `profiles` the folder with the profiles
    /// of the Console.
    pub(super) fn of(home: &Path, state: &Path, profiles: &Path) -> Self {
        look(home, state, profiles).unwrap_or(Self::Unreadable)
    }

    /// Track the file-backed Codex sign-in by metadata alone.
    pub(super) fn codex_file(home: &Path) -> Self {
        let path = home.join("auth.json");
        let Ok(file) = fs::symlink_metadata(&path) else {
            return Self::Unreadable;
        };
        if !file.is_file() {
            return Self::Unreadable;
        }
        Self::Files {
            files: BTreeMap::from([(
                path.clone(),
                Stamp {
                    file: file_identity(&path),
                    size: file.len(),
                    changed: file.modified().ok(),
                },
            )]),
            key: false,
        }
    }

    /// Whether `now` shows the same sign-in.
    pub(crate) fn is_still(&self, now: &Self) -> bool {
        *self != Self::Unreadable && self == now
    }

    /// Whether nothing of it has changed after that time.
    pub(super) fn unchanged_since(&self, at: i64) -> bool {
        let Self::Files { files, .. } = self else {
            return false;
        };
        files.values().all(|stamp| before(stamp.changed, at))
    }

    /// The answer was asked for this start. On macOS an unavailable observation can stay
    /// unavailable, but a different observation holds the start.
    pub(crate) fn allows_start(&self, now: &Self) -> bool {
        self.is_still(now)
            || (super::recovery_payer::scoped() && *self == Self::Unreadable && self == now)
    }
}

/// Whether a file with this time was there as it is at `at`, in milliseconds.
pub(super) fn before(changed: Option<SystemTime>, at: i64) -> bool {
    let since = changed.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok());
    since.is_some_and(|since| i64::try_from(since.as_millis()).is_ok_and(|time| time <= at))
}

fn look(home: &Path, state: &Path, profiles: &Path) -> io::Result<Mark> {
    let mut files = BTreeMap::new();
    let mut note = |path: PathBuf| -> io::Result<()> {
        if let Some(file) = there(fs::metadata(&path))? {
            let stamp = Stamp {
                file: file_identity(&path),
                size: file.len(),
                changed: file.modified().ok(),
            };
            files.insert(path, stamp);
        }
        Ok(())
    };
    note(home.join(".credentials.json"))?;
    note(profiles.join("active_config"))?;
    for folder in ["configs", "credentials"] {
        for entry in there(fs::read_dir(profiles.join(folder)))?
            .into_iter()
            .flatten()
        {
            note(entry?.path())?;
        }
    }
    let key = names_a_key(state)?;
    Ok(Mark::Files { files, key })
}

/// The error of the parser can carry a piece of the text, so it goes no further.
fn names_a_key(state: &Path) -> io::Result<bool> {
    let Some(file) = there(fs::File::open(state))? else {
        return Ok(false);
    };
    let state: State = serde_json::from_reader(BufReader::new(file))
        .map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
    Ok(state.key.is_some())
}

fn there<T>(found: io::Result<T>) -> io::Result<Option<T>> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An account's folder with a plan's sign-in, and the folder of the Console's profiles.
    struct Folder(tempfile::TempDir);

    impl Folder {
        fn new() -> Self {
            let folder = Self(tempfile::tempdir().unwrap());
            fs::create_dir(folder.home()).unwrap();
            folder.write("home/.credentials.json", "{}");
            folder.write("home/.claude.json", r#"{"numStartups": 1}"#);
            folder
        }

        fn home(&self) -> PathBuf {
            self.0.path().join("home")
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn look(&self) -> io::Result<Mark> {
            let home = self.home();
            let state = home.join(".claude.json");
            look(&home, &state, &self.0.path().join("profiles"))
        }

        fn mark(&self) -> Mark {
            self.look().unwrap_or(Mark::Unreadable)
        }
    }

    #[test]
    fn a_sign_in_in_any_of_its_places_changes_the_mark() {
        let events = [
            ("home/.credentials.json", r#"{"other": 1}"#),
            ("home/.claude.json", r#"{"primaryApiKey": "fixture"}"#),
            ("profiles/active_config", "work"),
            ("profiles/configs/work.json", "{}"),
            ("profiles/credentials/work.json", "{}"),
        ];
        for (path, text) in events {
            let folder = Folder::new();
            let before = folder.mark();
            assert!(before.is_still(&folder.mark()), "{path}");
            folder.write(path, text);
            assert!(!before.is_still(&folder.mark()), "{path}");
        }
    }

    /// The client writes its state again at every start.
    #[test]
    fn the_rest_of_the_clients_state_does_not_change_it() {
        let folder = Folder::new();
        let before = folder.mark();
        folder.write("home/.claude.json", r#"{"numStartups": 2, "more": [1]}"#);
        assert!(before.is_still(&folder.mark()));
    }

    #[test]
    fn what_cannot_be_read_is_never_the_same_and_tells_nothing() {
        let folder = Folder::new();
        folder.write("home/.claude.json", r#"{"primaryApiKey": "fixture-secret"#);
        let told = folder.look().unwrap_err();
        assert!(!format!("{told} {told:?}").contains("fixture-secret"));
        let mark = folder.mark();
        assert_eq!(mark, Mark::Unreadable);
        assert!(!mark.is_still(&folder.mark()));
    }

    #[test]
    fn the_mark_holds_no_value() {
        let folder = Folder::new();
        folder.write(
            "home/.claude.json",
            r#"{"primaryApiKey": "fixture-secret"}"#,
        );
        folder.write("home/.credentials.json", r#"{"token": "fixture-secret"}"#);
        let mark = folder.mark();
        assert!(matches!(mark, Mark::Files { key: true, .. }), "{mark:?}");
        assert!(!format!("{mark:?}").contains("fixture-secret"));
    }
}
