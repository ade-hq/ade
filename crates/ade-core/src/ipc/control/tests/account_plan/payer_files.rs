//! Settings that name another payer than the plan (docs/contracts/accounts.md 1.7), for the cases of
//! each road, and the search for what stands in them.
use super::{holds::store, *};
use std::io::{Read as _, Seek as _, SeekFrom};

/// What stands in the settings in place of a key, a token or an address. It may be seen nowhere else.
/// Put together here, so that no program holds it whole: on Windows the launchers in the data folder
/// are copies of the test itself.
fn value() -> String {
    ["fixture", "value", "that", "stays", "in", "its", "file"].join("-")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Names {
    Key,
    /// In the project's own settings.
    ProjectKey,
    KeyCommand,
    /// In the client's copy of what its server sets for an organisation.
    ServerKey,
    Address,
    /// A bearer token, whose payer nobody can tell.
    Way,
    /// A key beside the token of the person's own subscription.
    KeyBesideToken,
    /// The file is there, and it is no JSON.
    Unreadable,
    /// The token of the person's own subscription alone.
    Token,
}

impl Names {
    /// All that hold adehq back.
    pub(super) const PAYERS: [Self; 8] = [
        Self::Key,
        Self::ProjectKey,
        Self::KeyCommand,
        Self::ServerKey,
        Self::Address,
        Self::Way,
        Self::KeyBesideToken,
        Self::Unreadable,
    ];

    /// One of each kind.
    pub(super) const KINDS: [Self; 5] = [
        Self::Key,
        Self::KeyCommand,
        Self::Address,
        Self::Way,
        Self::Unreadable,
    ];

    /// The person writes it. Gives the file.
    pub(super) fn written(self, core: &Core, account: &Account) -> PathBuf {
        let folder = match self {
            Self::ProjectKey => core.root.path().join("team/.claude"),
            _ => account.home.clone(),
        };
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join(match self {
            Self::ServerKey => "remote-settings.json",
            _ => "settings.json",
        });
        let value = value();
        let env = |names: &[&str]| {
            let names = names.iter().map(|name| (*name).to_owned());
            let names: HashMap<_, _> = names.map(|name| (name, value.as_str())).collect();
            json!({"env": names}).to_string()
        };
        let text = match self {
            Self::Key | Self::ProjectKey | Self::ServerKey => env(&["ANTHROPIC_API_KEY"]),
            Self::KeyCommand => json!({"apiKeyHelper": format!("echo {value}")}).to_string(),
            Self::Address => env(&["ANTHROPIC_BASE_URL"]),
            Self::Way => env(&["ANTHROPIC_AUTH_TOKEN"]),
            Self::KeyBesideToken => env(&["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY"]),
            Self::Unreadable => format!("{{\"env\": {{\"ANTHROPIC_API_KEY\": \"{value}\""),
            Self::Token => env(&["CLAUDE_CODE_OAUTH_TOKEN"]),
        };
        fs::write(&file, text).unwrap();
        file
    }

    fn kind(self) -> &'static str {
        match self {
            Self::Key | Self::ProjectKey | Self::ServerKey | Self::KeyBesideToken => "key",
            Self::KeyCommand => "key_command",
            Self::Address => "address",
            Self::Way => "way",
            Self::Unreadable => "unreadable",
            Self::Token => unreachable!("the token of the plan holds nothing back"),
        }
    }

    pub(super) fn is_key(self) -> bool {
        self.kind().starts_with("key")
    }

    /// The answer names the kind and the file, and nothing else.
    #[track_caller]
    pub(super) fn is_named(self, named: &Value, file: &Path) {
        let path = named["path"].as_str();
        let path = path.unwrap_or_else(|| panic!("{self:?}: no file is named: {named}"));
        assert_eq!(*named, json!({"kind": self.kind(), "path": path}));
        assert!(!path.starts_with(r"\\?\"), "as a person writes it: {path}");
        let same = fs::canonicalize(path).unwrap() == fs::canonicalize(file).unwrap();
        assert!(same, "{path} is not {}", file.display());
    }
}

/// What the settings hold is in none of these answers, in no file that the core or its clients
/// wrote, and in no trace.
#[track_caller]
pub(super) fn assert_value_stays_in(file: &Path, core: &Core, answers: &[&Value]) {
    assert_stays_in(&value(), file, core, answers);
}

/// The same for another value.
#[track_caller]
pub(super) fn assert_stays_in(value: &str, file: &Path, core: &Core, answers: &[&Value]) {
    for answer in answers {
        assert!(!answer.to_string().contains(value), "an answer tells it");
    }
    let trace = format!("{:?}", core.trace.0.lock().unwrap());
    assert!(!trace.contains(value), "the trace tells it");
    let holds = |bytes: &[u8], what: &str| {
        let what = what.as_bytes();
        bytes.windows(what.len()).any(|part| part == what)
    };
    let file = fs::canonicalize(file).unwrap();
    let root = core.root.path().canonicalize().unwrap();
    let (mut folders, mut stored) = (vec![root], false);
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let (path, kind) = (entry.path(), entry.file_type().unwrap());
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() && path != file {
                let bytes = read_beside_locks(&path)
                    .unwrap_or_else(|error| panic!("{} is not searched: {error}", path.display()));
                assert!(!holds(&bytes, value), "{} tells it", path.display());
                stored |= holds(&bytes, "adehq") || holds(&bytes, "SQLite format 3");
            }
        }
    }
    assert!(stored, "the search has read what the core stored");
}

/// The whole file. Of SQLite's `-shm` all but the bytes 120 to 127, which are set aside for its
/// eight file locks and which it neither reads nor writes (sqlite.org/walformat.html, 2.1.3): on
/// Windows a read across a locked one fails.
fn read_beside_locks(path: &Path) -> std::io::Result<Vec<u8>> {
    const LOCKS: std::ops::Range<u64> = 120..128;
    if !path.to_string_lossy().ends_with("-shm") {
        return fs::read(path);
    }
    let (file, mut bytes) = (fs::File::open(path)?, Vec::new());
    (&file).take(LOCKS.start).read_to_end(&mut bytes)?;
    (&file).seek(SeekFrom::Start(LOCKS.end))?;
    (&file).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// As if this session had only been brought back with its window, and nobody had asked it for
/// anything since.
pub(super) fn only_brought_back(core: &Core, terminal: &Value) {
    let handle = store(core);
    let _held = handle.lock().unwrap();
    let mark =
        "UPDATE generations SET launch = json_set(launch, '$.adapter.brought_back', json('true'))
                WHERE terminal_id = ?1 AND n = ?2";
    let of = params![terminal["id"].as_str(), terminal["generation"].as_i64()];
    assert_eq!(core.db().execute(mark, of).unwrap(), 1);
}

pub(super) fn is_only_brought_back(core: &Core, terminal: &Value) -> bool {
    adapter(core, terminal).unwrap()["brought_back"] == true
}
