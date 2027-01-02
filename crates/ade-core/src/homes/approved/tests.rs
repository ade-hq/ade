use std::fs;

use ade_platform::{HostOs, fake::test_paths, host_os};

use super::*;
use crate::homes::RecordingFs;

struct Orchard {
    _dir: tempfile::TempDir,
    root: PathBuf,
    paths: Arc<dyn Paths>,
}

impl Orchard {
    /// `None` on Windows, where ADE copies nothing yet (1.6).
    fn new() -> Option<Self> {
        if host_os() == HostOs::Windows {
            ade_platform::fixture_fs::left_out(
                "the approval fixture needs native paths and launchers",
            );
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let paths = test_paths(&root, "orchard").unwrap();
        fs::create_dir_all(paths.home()).unwrap();
        fs::create_dir_all(&paths.dirs().data).unwrap();
        Some(Orchard {
            _dir: dir,
            root,
            paths,
        })
    }

    fn folder(&self) -> PathBuf {
        self.root.join("orchard")
    }

    fn put(&self, rel: &str, text: &str) {
        let path = self.folder().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn fs(&self) -> StdFs {
        StdFs::new(Arc::clone(&self.paths))
    }

    fn read(&self) -> Reading {
        read(&self.fs(), &self.folder(), &[]).unwrap_or_else(|why| panic!("refused: {why:?}"))
    }

    fn refusal(&self, folder: &Path, homes: &[PathBuf]) -> Option<Refusal> {
        read(&self.fs(), folder, homes).err()
    }

    fn store(&self) -> Store {
        Store::new(&self.paths.dirs().data, Arc::clone(&self.paths))
    }
}

const MARKER: &str = "---\nname: marker\ndescription: Marks a ripe fruit\n---\nMark it.\n";

fn left(reading: &Reading) -> Vec<(&str, Why, Option<&str>)> {
    reading
        .left_out
        .iter()
        .map(|left| (left.item.as_str(), left.why, left.detail.as_deref()))
        .collect()
}

fn names_of(reading: &Reading) -> Vec<&str> {
    reading
        .items
        .iter()
        .map(|item| item.name.as_str())
        .collect()
}

#[test]
fn each_item_left_out_is_named_with_its_reason() {
    let Some(orchard) = Orchard::new() else {
        return;
    };
    orchard.put("skills/marker/SKILL.md", MARKER);
    orchard.put("skills/marker/scripts/mark.sh", "echo ripe\n");
    orchard.put("skills/press/SKILL.md", MARKER);
    orchard.put("skills/press/keys/id_press", "not a real key");
    orchard.put(
        "skills/bell/SKILL.md",
        "---\nname: bell\ndescription: Rings\nhooks:\n  Stop: []\n---\nRing.\n",
    );
    orchard.put(
        "skills/horn/SKILL.md",
        "---\nname: horn\ndescription: Blows\nclaudecode:\n  hooks:\n    Stop: []\n---\nBlow.\n",
    );
    orchard.put("skills/basket/SKILL.md", "---\nname: basket\n---\nCarry.\n");
    orchard.put("skills/crate/notes.md", "no skill file here\n");
    orchard.put("skills/README.md", "loose\n");
    orchard.put("rules/fruit.md", "Wash the fruit.\n");
    orchard.put("rules/leaf.md", "---\nglobs: \"**/*.leaf\"\n---\nKeep.\n");
    orchard.put("rules/deep/root.md", "Never read.\n");
    orchard.put("hooks.jsonc", "{}");
    orchard.put("mcp.jsonc", "{}");
    orchard.put("notes.txt", "mine\n");

    let reading = orchard.read();
    assert_eq!(names_of(&reading), ["marker", "fruit.md"]);
    assert_eq!(
        left(&reading),
        [
            ("hooks.jsonc", Why::Hooks, None),
            ("mcp.jsonc", Why::Mcp, None),
            ("notes.txt", Why::Other, None),
            ("rules/deep", Why::Other, None),
            ("rules/leaf.md", Why::Unreadable, Some("globs")),
            ("skills/README.md", Why::Other, None),
            ("skills/basket", Why::NoDescription, None),
            ("skills/bell", Why::Hooks, None),
            ("skills/crate", Why::NoSkillFile, None),
            ("skills/horn", Why::Hooks, None),
            ("skills/press", Why::Credential, Some("keys/id_press")),
        ]
    );
}

#[test]
fn a_credential_file_is_never_opened_and_the_folder_is_not_changed() {
    let Some(orchard) = Orchard::new() else {
        return;
    };
    orchard.put("skills/press/SKILL.md", MARKER);
    orchard.put("skills/press/.env", "PRESS=1\n");
    orchard.put("rules/fruit.md", "Wash the fruit.\n");
    let recording = RecordingFs::new(orchard.fs());
    let reading = read(&recording, &orchard.folder(), &[]).unwrap_or_else(|why| panic!("{why:?}"));
    assert_eq!(names_of(&reading), ["fruit.md"]);
    let opened = recording.opened();
    assert!(!opened.is_empty());
    assert!(
        opened
            .iter()
            .all(|path| !path.starts_with(orchard.folder().join("skills/press"))),
        "{opened:?}"
    );
    // The block Rulesync needs is added to the copy only.
    orchard.store().approve("orchard", &reading, 1).unwrap();
    assert_eq!(
        fs::read_to_string(orchard.folder().join("rules/fruit.md")).unwrap(),
        "Wash the fruit.\n"
    );
}

#[test]
fn a_lost_setting_is_named() {
    let Some(orchard) = Orchard::new() else {
        return;
    };
    orchard.put(
        "skills/marker/SKILL.md",
        "---\nname: marker\ndescription: Marks\nallowed-tools: Read\nmodel: small\nlicense:\nclaudecode:\n  model: small\n---\nMark.\n",
    );
    orchard.put("rules/a.md", "---\npaths: [\"trees/**\"]\n---\nA\n");
    orchard.put("rules/b.md", "---\nglobs: [\"trees/**\"]\n---\nB\n");
    orchard.put("rules/c.md", "---\nglobs: [\"**/*\"]\n---\nC\n");
    orchard.put(
        "rules/d.md",
        "---\ntargets: [\"claudecode\"]\nglobs: [\"trees/**\"]\n---\nD\n",
    );
    orchard.put("rules/e.md", "---\ntargets: [\"cursor\"]\n---\nE\n");
    // A list that limits nothing saves no plain `paths`.
    orchard.put(
        "rules/f.md",
        "---\npaths: [\"trees/**\"]\nglobs: [\"**/*\"]\n---\nF\n",
    );
    orchard.put(
        "rules/g.md",
        "---\ntargets: [\"claudecode\"]\npaths: [\"trees/**\"]\nglobs: [\"**/*\"]\n---\nG\n",
    );
    let reading = orchard.read();
    let everywhere: Vec<_> = reading
        .items
        .iter()
        .map(|item| (item.name.as_str(), item.everywhere, item.only))
        .collect();
    assert_eq!(
        everywhere,
        [
            ("marker", None, None),
            ("a.md", Some(Everywhere::All), None),
            ("b.md", Some(Everywhere::Codex), None),
            ("c.md", None, None),
            ("d.md", None, Some(Client::ClaudeCode)),
            ("f.md", Some(Everywhere::All), None),
            ("g.md", Some(Everywhere::All), Some(Client::ClaudeCode)),
        ]
    );
    assert_eq!(reading.items[0].dropped, ["allowed-tools"]);
    assert_eq!(left(&reading), [("rules/e.md", Why::OtherClient, None)]);
}

#[test]
fn an_account_gets_one_skill_of_a_name() {
    let Some(orchard) = Orchard::new() else {
        return;
    };
    let skill = |folder: &str, name: &str, targets: &str| {
        orchard.put(
            &format!("skills/{folder}/SKILL.md"),
            &format!("---\nname: {name}\ndescription: Grows\ntargets: [{targets}]\n---\nGrow.\n"),
        );
    };
    // The folder called like the name stays, wherever it stands; else the first one.
    skill("a-draft", "apple", "\"*\"");
    skill("apple", "apple", "\"claudecode\"");
    skill("plum-one", "plum", "\"*\"");
    skill("plum-two", "plum", "\"codexcli\"");
    // Case makes no other name.
    skill("fig-one", "Fig", "\"*\"");
    skill("fig-two", "fig", "\"*\"");
    // One for each client is no clash.
    skill("pear-claude", "pear", "\"claudecode\"");
    skill("pear-codex", "pear", "\"codexcli\"");
    let reading = orchard.read();
    assert_eq!(
        names_of(&reading),
        ["apple", "fig-one", "pear-claude", "pear-codex", "plum-one"]
    );
    assert_eq!(
        left(&reading),
        [
            ("skills/a-draft", Why::SameName, Some("apple")),
            ("skills/fig-two", Why::SameName, Some("fig-one")),
            ("skills/plum-two", Why::SameName, Some("plum-one")),
        ]
    );
}

#[test]
fn a_folder_that_cannot_be_used_is_refused_with_the_reason() {
    let Some(orchard) = Orchard::new() else {
        return;
    };
    let folder = orchard.folder();
    assert_eq!(orchard.refusal(&folder, &[]), Some(Refusal::Gone));
    orchard.put("notes.txt", "mine\n");
    assert_eq!(orchard.refusal(&folder, &[]), Some(Refusal::NothingThere));
    orchard.put("skills/marker/SKILL.md", MARKER);
    assert_eq!(
        orchard.refusal(&folder, std::slice::from_ref(&folder)),
        Some(Refusal::ClientHome)
    );
    assert_eq!(orchard.refusal(&folder, &[]), None);

    // A Rulesync source is read through its own folder, unless it reads others as well.
    let source = orchard.root.join("source");
    fs::create_dir_all(source.join(".rulesync/rules")).unwrap();
    fs::write(source.join(".rulesync/rules/fruit.md"), "Wash.\n").unwrap();
    fs::write(source.join("rulesync.jsonc"), "{}").unwrap();
    assert_eq!(orchard.refusal(&source, &[]), None);
    fs::write(
        source.join("rulesync.jsonc"),
        "{\"inputRoots\": [\"/elsewhere\"]}",
    )
    .unwrap();
    assert_eq!(orchard.refusal(&source, &[]), Some(Refusal::OtherFolders));
}

#[test]
fn the_kept_copy_reads_as_what_was_approved_and_the_way_back_survives_the_folder() {
    let Some(orchard) = Orchard::new() else {
        return;
    };
    let store = orchard.store();
    assert_eq!(store.read().unwrap(), None);
    assert!(!store.back().unwrap());
    assert!(!store.off().unwrap());

    orchard.put("skills/marker/SKILL.md", MARKER);
    orchard.put("rules/fruit.md", "Wash the fruit.\n");
    let first = orchard.read();
    store.approve("orchard", &first, 1_000).unwrap();
    let approval = store.read().unwrap().unwrap();
    let kept = approval.current.clone().unwrap();
    assert_eq!(kept.hash, first.hash);
    assert_eq!(approval.previous, None);
    assert_eq!(store.items(&kept).unwrap(), first.items);

    orchard.put("rules/fruit.md", "Peel the fruit.\n");
    let second = orchard.read();
    assert_ne!(second.hash, first.hash);
    store.approve("orchard", &second, 2_000).unwrap();
    // The same content again is not a new version, only a later confirmation.
    store.approve("orchard", &second, 3_000).unwrap();
    fs::remove_dir_all(orchard.folder()).unwrap();
    assert!(store.back().unwrap());
    let approval = store.read().unwrap().unwrap();
    let current = approval.current.clone().unwrap();
    assert_eq!(current.hash, first.hash);
    assert_eq!(approval.previous.unwrap().hash, second.hash);
    assert_eq!(store.items(&current).unwrap(), first.items);
    // Each version keeps the time it was confirmed at, there and back again.
    let times = || {
        let approval = store.read().unwrap().unwrap();
        [approval.current, approval.previous].map(|kept| kept.map(|kept| kept.approved_at))
    };
    assert_eq!(times(), [Some(1_000), Some(3_000)]);
    assert!(store.back().unwrap());
    assert_eq!(times(), [Some(3_000), Some(1_000)]);
    assert!(store.back().unwrap());

    assert!(store.off().unwrap());
    let approval = store.read().unwrap().unwrap();
    assert_eq!(approval.revision("c0"), "c0");
    assert!(store.roots("c0").unwrap().is_empty());
    assert!(store.back().unwrap());
    let approval = store.read().unwrap().unwrap();
    assert_eq!(copy_of(&approval.revision("c0")), Some(first.hash.as_str()));
    assert!(store.roots("c0+../elsewhere").is_err());
}

#[test]
fn only_copies_that_can_be_written_again_are_kept() {
    let Some(orchard) = Orchard::new() else {
        return;
    };
    let store = orchard.store();
    let mut hashes = Vec::new();
    for text in ["one\n", "two\n", "three\n", "four\n"] {
        orchard.put("rules/fruit.md", text);
        let reading = orchard.read();
        store.approve("orchard", &reading, 1).unwrap();
        hashes.push(reading.hash);
    }
    // Waiting work of an account still names the second copy.
    let account = "0193f0e8-1111-7222-8333-444455556666";
    StateStore::new(
        orchard.paths.dirs().data.join("projection"),
        Arc::clone(&orchard.paths),
    )
    .write(
        account,
        &crate::homes::projector::ProjectionState {
            pending: Some(Pending::Apply(format!("c0+{}", hashes[1]))),
            ..Default::default()
        },
    )
    .unwrap();
    store.prune().unwrap();
    let copies = orchard.paths.dirs().data.join(FOLDER);
    let there: Vec<bool> = hashes
        .iter()
        .map(|hash| copies.join(hash).is_dir())
        .collect();
    assert_eq!(there, [false, true, true, true]);
}
