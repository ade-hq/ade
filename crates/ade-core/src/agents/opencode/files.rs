//! What ADE reads itself of the person's OpenCode settings, before any OpenCode runs
//! (adapters.md 6.8).
//!
//! It answers early questions only: whether a model is named at all, and what has to be off from
//! the start. Which model runs is decided by OpenCode's own merge, once the launch's server has
//! made it. ADE does not see every place: the settings that come with a sign-in, a project's
//! personal folder and macOS profiles stay out.

use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use ade_platform::{Environment, HostOs};
use serde_json::{Map, Value, json};

use super::{CONTENT, choice::Settings};
use crate::homes::{jsonc, source::parse_front_matter};

const NAMES: [&str; 2] = ["opencode.json", "opencode.jsonc"];
const MAX_FILE: u64 = 1024 * 1024;
/// Entries of all agent folders together.
const MAX_AGENT_ENTRIES: usize = 2_000;

/// The settings ADE could read, in OpenCode's order.
#[derive(Default)]
pub(crate) struct Files {
    documents: Vec<Value>,
    /// Agents by their id, from the weakest to the strongest.
    agents: Vec<(String, Value)>,
    seen: usize,
    /// Something is there that ADE cannot read. Only OpenCode can say what it names.
    unread: bool,
}

/// An organization's folder.
fn system() -> PathBuf {
    match ade_platform::host_os() {
        HostOs::Linux => "/etc/opencode".into(),
        HostOs::Macos => "/Library/Application Support/opencode".into(),
        HostOs::Windows => "C:\\ProgramData\\opencode".into(),
    }
}

/// Read the settings of a launch with this environment in this folder.
pub(crate) fn read(env: &Environment, cwd: &Path) -> Files {
    read_with(env, cwd, &system())
}

fn read_with(env: &Environment, cwd: &Path, system: &Path) -> Files {
    let mut files = Files::default();
    if let Some(config) = env.get(OsStr::new("XDG_CONFIG_HOME")) {
        files.folder(&Path::new(config).join("opencode"));
    }
    let mut folders: Vec<_> = cwd.ancestors().collect();
    folders.reverse();
    for folder in &folders {
        files.settings_in(folder);
    }
    for folder in &folders {
        files.folder(&folder.join(".opencode"));
    }
    if let Some(content) = env.get(OsStr::new(CONTENT)) {
        files.document(content.to_str().map(str::as_bytes));
    }
    files.folder(system);
    files
}

impl Files {
    /// Whether a new session gets a model from the settings, as far as ADE can tell. What it
    /// cannot read counts as a yes: then OpenCode decides.
    pub(crate) fn name_a_model(&self) -> bool {
        self.unread
            || self.documents.iter().any(|info| !info["model"].is_null())
            || self
                .agent(self.default_agent())
                .is_some_and(|model| !model.is_null())
    }

    /// The same as a server gives it. What ADE cannot read is not in it.
    pub(crate) fn settings(self) -> Settings {
        Settings {
            entries: self
                .documents
                .into_iter()
                .map(|info| json!({"type": "document", "info": info}))
                .collect(),
            agents: self
                .agents
                .into_iter()
                .map(|(id, model)| json!({"id": id, "model": model}))
                .collect(),
        }
    }

    fn default_agent(&self) -> &str {
        self.documents
            .iter()
            .rev()
            .find_map(|info| info["default_agent"].as_str())
            .unwrap_or("build")
    }

    fn agent(&self, id: &str) -> Option<&Value> {
        self.agents
            .iter()
            .rev()
            .find(|(agent, model)| agent == id && !model.is_null())
            .map(|(_, model)| model)
    }

    /// A folder of settings, with the agents it holds as files.
    fn folder(&mut self, folder: &Path) {
        self.settings_in(folder);
        for (name, nested) in [
            ("agent", true),
            ("agents", true),
            ("mode", false),
            ("modes", false),
        ] {
            let root = folder.join(name);
            self.agents_in(&root, &root, nested);
        }
    }

    fn settings_in(&mut self, folder: &Path) {
        for name in NAMES {
            match read_file(&folder.join(name)) {
                Ok(None) => {}
                Ok(Some(bytes)) => self.document(Some(&bytes)),
                Err(_) => self.unread = true,
            }
        }
    }

    fn document(&mut self, bytes: Option<&[u8]>) {
        let Some(Value::Object(mut info)) = bytes.and_then(jsonc::parse) else {
            self.unread = true;
            return;
        };
        // OpenCode also takes the names of its first version.
        if let Some(model) = info.remove("small_model") {
            self.agents.push(("title".into(), model));
        }
        for name in ["agent", "mode", "agents"] {
            let agents = info.remove(name);
            for (id, agent) in agents
                .as_ref()
                .and_then(Value::as_object)
                .unwrap_or(&Map::new())
            {
                self.agents.push((id.clone(), agent["model"].clone()));
            }
        }
        if let Some(commands) = info.remove("command") {
            info.entry("commands").or_insert(commands);
        }
        self.documents.push(Value::Object(info));
    }

    fn agents_in(&mut self, root: &Path, folder: &Path, nested: bool) {
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) => {
                self.unread |= !absent(&error);
                return;
            }
        };
        for entry in entries {
            self.seen += 1;
            let Some(path) = entry
                .ok()
                .map(|entry| entry.path())
                .filter(|_| self.seen <= MAX_AGENT_ENTRIES)
            else {
                self.unread = true;
                return;
            };
            if path.is_dir() {
                if nested {
                    self.agents_in(root, &path, nested);
                }
            } else if path.extension().is_some_and(|extension| extension == "md") {
                self.agent_file(root, &path);
            }
        }
    }

    fn agent_file(&mut self, root: &Path, path: &Path) {
        let front = read_file(path)
            .map_err(drop)
            .and_then(|bytes| parse_front_matter(&bytes.unwrap_or_default()));
        match front {
            Ok(Some(front)) => {
                let id = front["name"].as_str().map_or_else(
                    || {
                        let path = path.strip_prefix(root).unwrap_or(path).with_extension("");
                        path.to_string_lossy().replace('\\', "/")
                    },
                    str::to_owned,
                );
                self.agents.push((id, front["model"].clone()));
            }
            Ok(None) => {}
            Err(()) => self.unread = true,
        }
    }
}

fn absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn read_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Err(error) if absent(&error) => return Ok(None),
        file => file?,
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the settings in these files name a model, and what of OpenCode stays on.
    fn found(files: &[(&str, &str)], content: Option<&str>) -> (bool, bool, Value) {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("projects/one");
        std::fs::create_dir_all(&cwd).unwrap();
        for (path, text) in files {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut env = Environment::new();
        env.set("XDG_CONFIG_HOME", root.path().join("config").as_os_str());
        if let Some(content) = content {
            env.set(CONTENT, content);
        }
        let files = read_with(&env, &cwd, &root.path().join("system"));
        let named = files.name_a_model();
        let switches = files.settings().switches(None);
        let content = switches.write(&mut Map::new(), "{}").unwrap();
        let content: Value = serde_json::from_str(&content).unwrap();
        (named, switches.free, content["experimental"].clone())
    }

    #[test]
    fn a_model_is_found_wherever_the_person_names_it() {
        let model = r#"{"model": "standin/preset"}"#;
        let agent = "---\nmodel: standin/preset\n---\nYou build.\n";
        for (files, content) in [
            (vec![("config/opencode/opencode.json", model)], None),
            (
                vec![("opencode.jsonc", "{\"model\": \"a/b\", /* ours */}")],
                None,
            ),
            (vec![("projects/one/opencode.json", model)], None),
            (vec![("projects/one/.opencode/opencode.json", model)], None),
            (vec![("system/opencode.json", model)], None),
            (vec![("config/opencode/agent/build.md", agent)], None),
            (vec![("projects/.opencode/modes/build.md", agent)], None),
            (vec![], Some(model)),
            (vec![], Some(r#"{"agent": {"build": {"model": "a/b"}}}"#)),
            (
                vec![("projects/.opencode/agents/team/lead.md", agent)],
                Some(r#"{"default_agent": "team/lead"}"#),
            ),
            // The value is OpenCode's to find.
            (vec![], Some(r#"{"model": "{env:MADE_UP}"}"#)),
        ] {
            assert!(found(&files, content).0, "{files:?} {content:?}");
        }
        for (files, content) in [
            (vec![], None),
            (vec![("config/opencode/opencode.json", "{}")], None),
            (vec![("projects/two/opencode.json", model)], None),
            // Another agent's model is not the one a new session gets.
            (vec![("config/opencode/agent/review.md", agent)], None),
            (vec![("config/opencode/mode/deep/build.md", agent)], None),
            (vec![], Some(r#"{"small_model": "a/b", "share": "manual"}"#)),
        ] {
            assert!(!found(&files, content).0, "{files:?} {content:?}");
        }
    }

    /// OpenCode may read what ADE cannot, so it is not said to name nothing, and what is off by
    /// itself stays off.
    #[test]
    fn a_file_ade_cannot_read_leaves_the_question_to_opencode() {
        let off = json!({"image_generate": false, "video_generate": false});
        for file in [
            ("config/opencode/opencode.json", "{\"model\": "),
            ("projects/one/opencode.json", "[]"),
            ("projects/one/opencode.json", "{\"model\": {env:MADE_UP}}"),
            ("config/opencode/agent/review.md", "---\nmodel: a/b\n"),
            ("config/opencode/opencode.json/folder", ""),
        ] {
            assert_eq!(found(&[file], None), (true, false, off.clone()), "{file:?}");
        }
        assert_eq!(found(&[], Some("{\"open")), (true, false, off));
    }

    #[test]
    fn a_named_media_model_and_a_named_free_model_are_found_too() {
        let painter = r#"{"experimental": {"image_generate": {"model": "standin/painter"}}}"#;
        let on = r#"{"experimental": {"image_generate": true}}"#;
        let global = ("config/opencode/opencode.json", painter);
        assert_eq!(
            found(&[global], None),
            (false, false, json!({"video_generate": false}))
        );
        let off = json!({"image_generate": false, "video_generate": false});
        assert_eq!(found(&[global], Some(on)), (false, false, off));
        let free = "---\nmodel: opencode/made-up-free\n---\n";
        for (path, text) in [
            ("projects/one/.opencode/agent/side.md", free),
            (
                "projects/one/opencode.json",
                r#"{"command": {"ask": {"model": "opencode/made-up-free"}}}"#,
            ),
        ] {
            let (named, on, _) = found(&[(path, text)], None);
            assert_eq!((named, on), (false, true), "{path}");
        }
    }
}
