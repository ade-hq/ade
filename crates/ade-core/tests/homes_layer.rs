//! S11-i acceptance (docs/contracts/homes.md section 7): ADE's layer in the owner's Rulesync.
//! Fixtures are synthetic fake Rulesync folders and fake homes; nothing here reads the owner's
//! Rulesync folder or homes. The runs of the pinned Rulesync need Node and Git and are Linux only,
//! like the other fixtures that supervise real processes.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_core::{
    git::{GitRunner, refresh_git},
    homes::{
        Client, Feature, StdFs,
        hashing::{sha256_hex, tree_digest},
        layer::{
            ItemKind, LayerItem, LayerItems, LayerPaths,
            build::{LayerBuilder, Selection},
            check::{ChangedBy, CheckRequest, Checker, ItemState, Unverified, leftovers},
            config::{
                Blocker, ConfigFile, LayerSource, RulesyncVersion, Version, rulesync_version,
            },
            marker,
            state::{
                LayerState, LineContext, LineState, LocalFileOutcome, StateStore, WriteOutcome,
                apply, disable, preview,
            },
        },
        project::OwnerRoot,
        rulesync::{GenerateRequest, Runtime, generate},
        source::{CONFIG, Change, RunnerGit, SourceRepo},
    },
    store::UnitKind,
};
use ade_platform::{
    Environment, Paths, Platform, PlatformConfig,
    fake::test_paths,
    fixture_fs::{link_directory, link_file},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

struct Machine {
    _dir: TempDir,
    root: PathBuf,
    paths: Arc<dyn Paths>,
    platform: Arc<Platform>,
    runner: GitRunner,
}

fn on_path(program: &str) -> PathBuf {
    let path = std::env::var_os("PATH").expect("a PATH");
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("{program} on the runner's PATH"))
}

fn package_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../node_modules/rulesync")
        .canonicalize()
        .expect("the locked dependencies are installed")
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let suffix = format!("l{}", &Uuid::now_v7().simple().to_string()[20..]);
        let paths = test_paths(&root, &suffix).unwrap();
        fs::create_dir_all(paths.home()).unwrap();
        let platform = Arc::new(
            ade_platform::native(PlatformConfig {
                root_override: Some(root.clone()),
                instance_suffix: Some(suffix),
                paths_override: Some(Arc::clone(&paths)),
                ..PlatformConfig::default()
            })
            .unwrap(),
        );
        let runner = GitRunner::new(
            Arc::clone(&platform),
            Arc::new(Mutex::new(UnitKind::Unknown)),
        );
        let mut env = Environment::new();
        env.set("PATH", std::env::var_os("PATH").unwrap());
        env.set("HOME", paths.home());
        refresh_git(&runner, paths.home(), Some(on_path("git")), env).unwrap();
        Machine {
            _dir: dir,
            root,
            paths,
            platform,
            runner,
        }
    }

    fn home(&self) -> PathBuf {
        self.paths.home().to_owned()
    }

    fn fs(&self) -> StdFs {
        StdFs::new(Arc::clone(&self.paths))
    }

    fn layer(&self) -> PathBuf {
        LayerPaths::new(&*self.paths).layer
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

const RULE: &str =
    "---\nroot: false\ntargets: [\"*\"]\ndescription: Rule\nglobs: [\"**/*\"]\n---\nRule body\n";
const SKILL: &str = "---\nname: own\ndescription: Own skill\n---\nOwn body\n";

/// The fake Rulesync folder `~/.config/rulesync` with its `.rulesync` tree and a second root.
fn rulesync_folder(machine: &Machine, base: impl Fn(&Path) -> String) -> PathBuf {
    let dir = machine.home().join(".config/rulesync");
    write(&dir.join("rulesync.jsonc"), &base(&dir));
    for root in [".rulesync", "second/.rulesync"] {
        write(&dir.join(root).join("rules/mine.md"), RULE);
        write(&dir.join(root).join("skills/own/SKILL.md"), SKILL);
    }
    dir
}

/// A fake `rulesync` on `PATH`: a link into an npm-style package folder.
fn rulesync_on_path(machine: &Machine, version: Option<&str>) -> Vec<PathBuf> {
    let bin = machine.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    match version {
        Some(version) => {
            let package = machine.root.join("lib/node_modules/rulesync");
            write(&package.join("dist/cli/index.js"), "// fake\n");
            write(
                &package.join("package.json"),
                &json!({"name": "rulesync", "version": version}).to_string(),
            );
            link_file(&package.join("dist/cli/index.js"), &bin.join("rulesync")).unwrap();
        }
        // A single-binary install: no package metadata anywhere above it.
        None => write(&bin.join("rulesync"), "binary\n"),
    }
    vec![bin]
}

enum Consent {
    /// The dialog's exact content.
    Shown,
    /// The owner did not choose.
    None,
    /// Content the owner did not see.
    Stale,
}

struct Case {
    machine: Machine,
    dir: PathBuf,
    outcome: WriteOutcome,
    before: String,
    after: String,
}

fn case(
    base: impl Fn(&Path) -> String,
    extras: &[(&str, &str)],
    version: Option<&str>,
    consent: Consent,
) -> Case {
    let machine = Machine::new();
    let dir = rulesync_folder(&machine, base);
    for (name, text) in extras {
        write(&dir.join(name), text);
    }
    fs::create_dir_all(machine.layer()).unwrap();
    let fs_ = machine.fs();
    let path_dirs = rulesync_on_path(&machine, version);
    let context = LineContext {
        paths: &*machine.paths,
        fs: &fs_,
        dir: &dir,
        path_dirs: &path_dirs,
    };
    let content = preview(&context).unwrap().line.content;
    let before = tree_digest(&dir).unwrap();
    let outcome = apply(
        &context,
        match consent {
            Consent::Shown => Some(content.as_str()),
            Consent::None => None,
            Consent::Stale => Some("{}\n"),
        },
    )
    .unwrap();
    let after = tree_digest(&dir).unwrap();
    Case {
        machine,
        dir,
        outcome,
        before,
        after,
    }
}

fn absolute_roots(dir: &Path) -> String {
    format!(
        r#"{{ "targets": ["claudecode"], "features": ["rules", "skills"], "delete": false,
            "inputRoots": ["{0}/.rulesync", "{0}/second/.rulesync"] }}"#,
        dir.display()
    )
}

#[test]
fn a_base_file_with_absolute_roots_gives_the_layer_then_his_roots_created_exclusively() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let written = case(absolute_roots, &[], Some("43.20.0"), Consent::Shown);
    let local = written.dir.join("rulesync.local.jsonc");
    assert_eq!(
        written.outcome,
        WriteOutcome::Written {
            path: local.clone(),
            hash: sha256_hex(&fs::read(&local).unwrap())
        }
    );
    let parsed: Value = serde_json::from_slice(&fs::read(&local).unwrap()).unwrap();
    let layer = written.machine.layer();
    assert_eq!(
        parsed,
        json!({"inputRoots": [
            layer,
            written.dir.join(".rulesync"),
            written.dir.join("second/.rulesync")
        ]})
    );
    // His own files kept their bytes: only the new file differs.
    assert_ne!(written.before, written.after);
    assert_eq!(
        fs::read_to_string(written.dir.join("rulesync.jsonc")).unwrap(),
        absolute_roots(&written.dir)
    );
    let state = StateStore {
        paths: &*written.machine.paths,
        fs: &written.machine.fs(),
    }
    .read()
    .unwrap();
    assert_eq!(state.state, LineState::Written);
    assert_eq!(state.local_file, Some(local.clone()));
    assert_eq!(
        state.local_hash.as_deref(),
        Some(sha256_hex(&fs::read(&local).unwrap()).as_str())
    );

    // A second try finds the file and writes nothing: it is never opened for writing.
    let fs_ = written.machine.fs();
    let path_dirs = rulesync_on_path_again(&written.machine);
    let context = LineContext {
        paths: &*written.machine.paths,
        fs: &fs_,
        dir: &written.dir,
        path_dirs: &path_dirs,
    };
    let again = preview(&context).unwrap();
    let digest = tree_digest(&written.dir).unwrap();
    assert_eq!(
        apply(&context, Some(&again.line.content)).unwrap(),
        WriteOutcome::Shown(vec![Blocker::ExistingLocalFile])
    );
    assert_eq!(tree_digest(&written.dir).unwrap(), digest);
    assert_eq!(
        StateStore {
            paths: &*written.machine.paths,
            fs: &fs_
        }
        .read()
        .unwrap()
        .state,
        LineState::Written
    );

    // `inputRoot` expands to `<inputRoot>/.rulesync`.
    let single = case(
        |dir| {
            format!(
                r#"{{ "targets": ["claudecode"], "inputRoot": "{}/second" }}"#,
                dir.display()
            )
        },
        &[],
        Some("43.20.0"),
        Consent::Shown,
    );
    let parsed: Value =
        serde_json::from_slice(&fs::read(single.dir.join("rulesync.local.jsonc")).unwrap())
            .unwrap();
    assert_eq!(
        parsed,
        json!({"inputRoots": [single.machine.layer(), single.dir.join("second/.rulesync")]})
    );
}

fn rulesync_on_path_again(machine: &Machine) -> Vec<PathBuf> {
    vec![machine.root.join("bin")]
}

/// A failed condition: its name, his base file, extra files, the version on `PATH`, the blockers.
type Row<'a> = (
    &'a str,
    Box<dyn Fn(&Path) -> String>,
    Vec<(&'a str, &'a str)>,
    Option<&'a str>,
    Vec<Blocker>,
);

#[test]
fn every_failed_condition_writes_nothing_and_shows_the_line_with_its_reason() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let relative =
        |_: &Path| r#"{ "targets": ["claudecode"], "inputRoots": ["mine/.rulesync"] }"#.to_owned();
    let global = |dir: &Path| {
        format!(
            r#"{{ "global": true, "inputRoots": ["{}/.rulesync"] }}"#,
            dir.display()
        )
    };
    let wrapper = (
        "wrapper.jsonc",
        r#"{ "targets": ["codexcli"], "inputRoots": ["/elsewhere/.rulesync"] }"#,
    );
    let plain_json = ("package.json", r#"{ "name": "x", "version": "1.0.0" }"#);
    let local = ("rulesync.local.jsonc", r#"{ "targets": ["claudecode"] }"#);
    let local_global = ("rulesync.local.jsonc", r#"{ "global": false }"#);

    type Base = fn(&Path) -> String;
    let no_key: Base = |_| r#"{ "targets": ["claudecode"], "delete": false }"#.to_owned();
    let cases: Vec<Row> = vec![
        (
            "no root key",
            Box::new(no_key),
            vec![],
            Some("43.20.0"),
            vec![Blocker::NoRootKey],
        ),
        (
            "a relative entry",
            Box::new(relative),
            vec![],
            Some("43.20.0"),
            vec![Blocker::RelativeEntry("mine/.rulesync".into())],
        ),
        (
            "a second base file",
            Box::new(absolute_roots),
            vec![wrapper],
            Some("43.20.0"),
            vec![Blocker::SecondBaseFile("wrapper.jsonc".into())],
        ),
        (
            "an existing local file",
            Box::new(absolute_roots),
            vec![local],
            Some("43.20.0"),
            vec![Blocker::ExistingLocalFile],
        ),
        (
            "a global key in the base file",
            Box::new(global),
            vec![],
            Some("43.20.0"),
            vec![Blocker::GlobalKey(ConfigFile::Base)],
        ),
        (
            "a global key in the local file",
            Box::new(absolute_roots),
            vec![local_global],
            Some("43.20.0"),
            vec![
                Blocker::ExistingLocalFile,
                Blocker::GlobalKey(ConfigFile::Local),
            ],
        ),
        (
            "a version below v43.18.1",
            Box::new(absolute_roots),
            vec![],
            Some("43.18.0"),
            vec![Blocker::VersionBelowMinimum(Version {
                major: 43,
                minor: 18,
                patch: 0,
            })],
        ),
        (
            "an unknown version",
            Box::new(absolute_roots),
            vec![],
            None,
            vec![Blocker::VersionUnknown],
        ),
    ];
    for (name, base, extras, version, blockers) in cases {
        let result = case(&base, &extras, version, Consent::Shown);
        assert_eq!(result.outcome, WriteOutcome::Shown(blockers), "{name}");
        // His folder keeps its tree hash: no file was written, and an existing local file kept
        // its content.
        assert_eq!(result.before, result.after, "{name}");
        if name != "an existing local file" && name != "a global key in the local file" {
            assert!(!result.dir.join("rulesync.local.jsonc").exists(), "{name}");
        }
        let state = StateStore {
            paths: &*result.machine.paths,
            fs: &result.machine.fs(),
        }
        .read()
        .unwrap();
        assert_eq!(state.state, LineState::Shown, "{name}");
        assert_eq!(state.local_hash, None, "{name}");
    }

    // The line is still shown, naming the base file and the working folder it assumes.
    let none = Machine::new();
    let dir = rulesync_folder(&none, |_| r#"{ "targets": ["claudecode"] }"#.to_owned());
    let fs_ = none.fs();
    let path_dirs = rulesync_on_path(&none, Some("43.20.0"));
    let plan = preview(&LineContext {
        paths: &*none.paths,
        fs: &fs_,
        dir: &dir,
        path_dirs: &path_dirs,
    })
    .unwrap();
    assert_eq!(plan.line.base_file, dir.join("rulesync.jsonc"));
    assert_eq!(plan.line.working_folder, dir);
    assert_eq!(plan.line.local_file, dir.join("rulesync.local.jsonc"));
    assert_eq!(plan.line.roots, [none.layer(), dir.join(".rulesync")]);

    // A plain `package.json` beside the base file holds no Rulesync key and blocks nothing.
    let fine = case(
        absolute_roots,
        &[plain_json],
        Some("43.20.0"),
        Consent::Shown,
    );
    assert!(matches!(fine.outcome, WriteOutcome::Written { .. }));
}

fn rulesync_version_of(text: &str) -> RulesyncVersion {
    let machine = Machine::new();
    let path_dirs = rulesync_on_path(&machine, Some(text));
    rulesync_version(&machine.fs(), &path_dirs)
}

#[test]
fn the_owner_must_choose_and_see_the_content_before_anything_is_written() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let unchosen = case(absolute_roots, &[], Some("43.20.0"), Consent::None);
    assert_eq!(unchosen.outcome, WriteOutcome::NotChosen);
    assert_eq!(unchosen.before, unchosen.after);
    let stale = case(absolute_roots, &[], Some("43.20.0"), Consent::Stale);
    assert_eq!(stale.outcome, WriteOutcome::Changed);
    assert_eq!(stale.before, stale.after);
    for result in [&unchosen, &stale] {
        assert!(!result.dir.join("rulesync.local.jsonc").exists());
        assert_eq!(
            StateStore {
                paths: &*result.machine.paths,
                fs: &result.machine.fs()
            }
            .read()
            .unwrap()
            .state,
            LineState::Off
        );
    }
}

#[test]
fn the_version_row_reads_package_metadata_and_runs_nothing() {
    if std::env::consts::OS != "linux" {
        return;
    }
    for (version, known) in [("43.20.0", true), ("46.0.0", true), ("43.18.1", true)] {
        let found = rulesync_version_of(version);
        assert_eq!(
            known,
            matches!(found, RulesyncVersion::Known(_)),
            "{version}"
        );
    }
    let machine = Machine::new();
    let single = rulesync_on_path(&machine, None);
    assert_eq!(
        rulesync_version(&machine.fs(), &single),
        RulesyncVersion::Unknown
    );
    assert_eq!(
        rulesync_version(&machine.fs(), &[]),
        RulesyncVersion::Unknown
    );
    // A relative `PATH` entry is not the program.
    assert_eq!(
        rulesync_version(&machine.fs(), &[PathBuf::from("bin")]),
        RulesyncVersion::Unknown
    );
}

#[test]
fn the_local_file_row_reads_keys_and_the_second_base_file_by_name() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let machine = Machine::new();
    let dir = rulesync_folder(&machine, absolute_roots);
    write(
        &dir.join("rulesync.local.jsonc"),
        r#"{ // override
            "targets": ["*"], "global": false, "other": "dropped" }"#,
    );
    write(
        &dir.join("notes.json"),
        r#"{ "targets": "not a base file? it has the key" }"#,
    );
    write(&dir.join("auth.json"), r#"{ "targets": ["never opened"] }"#);
    let fs_ = machine.fs();
    let source = LayerSource::read(&fs_, &dir).unwrap();
    assert!(
        source
            .local
            .as_ref()
            .is_some_and(|local| local.keys.is_some())
    );
    assert_eq!(source.targets(), Client::ALL.to_vec());
    assert_eq!(source.global(), Some(false));
    // `notes.json` holds a Rulesync key name; `auth.json` is a credential name and is not read.
    assert_eq!(source.other_base_files, ["notes.json"]);
    assert_eq!(
        source.his_roots().roots,
        [dir.join(".rulesync"), dir.join("second/.rulesync")]
    );
}

#[test]
fn turning_the_layer_off_empties_the_folder_and_removes_the_file_only_while_unchanged() {
    if std::env::consts::OS != "linux" {
        return;
    }
    for tampered in [false, true] {
        let result = case(absolute_roots, &[], Some("43.20.0"), Consent::Shown);
        let machine = &result.machine;
        let local = result.dir.join("rulesync.local.jsonc");
        write(&machine.layer().join("rules/x.md"), "x\n");
        write(&machine.layer().join("skills/s/SKILL.md"), "s\n");
        if tampered {
            fs::write(&local, "{ \"inputRoots\": [] }\n").unwrap();
        }
        let report = disable(&*machine.paths, &machine.fs(), &[]).unwrap();
        assert_eq!(report.emptied.rules, ["x"].map(String::from).into());
        assert_eq!(report.emptied.skills, ["s"].map(String::from).into());
        assert!(report.cleanup_failures.is_empty());
        // The folder is kept, and empty: Rulesync fails a run whose first root is missing.
        assert!(machine.layer().is_dir());
        assert_eq!(fs::read_dir(machine.layer()).unwrap().count(), 0);
        let state = StateStore {
            paths: &*machine.paths,
            fs: &machine.fs(),
        }
        .read()
        .unwrap();
        if tampered {
            assert_eq!(report.local_file, LocalFileOutcome::Changed(local.clone()));
            assert_eq!(
                fs::read_to_string(&local).unwrap(),
                "{ \"inputRoots\": [] }\n"
            );
            assert_eq!(state.state, LineState::Written);
        } else {
            assert_eq!(report.local_file, LocalFileOutcome::Removed(local.clone()));
            assert!(!local.exists());
            assert_eq!(state, LayerState::default());
        }
        // His own files are untouched either way.
        assert_eq!(
            fs::read_to_string(result.dir.join("rulesync.jsonc")).unwrap(),
            absolute_roots(&result.dir)
        );
    }

    // A line that was only shown is never deleted: ADE did not create it.
    let shown = case(
        |_| r#"{ "targets": ["claudecode"] }"#.to_owned(),
        &[],
        Some("43.20.0"),
        Consent::Shown,
    );
    write(
        &shown.dir.join("rulesync.local.jsonc"),
        "{ \"mine\": true }\n",
    );
    let report = disable(&*shown.machine.paths, &shown.machine.fs(), &[]).unwrap();
    assert_eq!(report.local_file, LocalFileOutcome::NotCreated);
    assert!(shown.dir.join("rulesync.local.jsonc").exists());
}

fn layer_change(team_body: &str) -> Change {
    let rule = |root: bool, name: &str, body: &str| {
        format!(
            "---\nroot: {root}\ntargets: [\"*\"]\ndescription: {name}\nglobs: [\"**/*\"]\n---\n{body}\n"
        )
        .into_bytes()
    };
    let skill = |name: &str| {
        format!("---\nname: {name}\ndescription: ADE {name}\n---\nADE {name} body\n").into_bytes()
    };
    Change {
        put: vec![
            (
                ".rulesync/rules/overview.md".into(),
                rule(true, "Root", "ROOT RULE OF ADE"),
            ),
            (
                ".rulesync/rules/team.md".into(),
                rule(false, "Team", team_body),
            ),
            (".rulesync/skills/demo/SKILL.md".into(), skill("demo")),
            (
                ".rulesync/skills/demo/helper.sh".into(),
                b"echo x\n".to_vec(),
            ),
            (".rulesync/skills/extra/SKILL.md".into(), skill("extra")),
            (
                ".rulesync/mcp.jsonc".into(),
                br#"{ "mcpServers": { "alpha": { "command": "npx", "args": ["-y", "alpha"] } } }"#
                    .to_vec(),
            ),
        ],
        remove: vec![],
        message: "Layer fixture".into(),
    }
}

fn names(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

fn items(rules: &[&str], skills: &[&str]) -> LayerItems {
    LayerItems {
        rules: rules.iter().map(|name| (*name).to_owned()).collect(),
        skills: skills.iter().map(|name| (*name).to_owned()).collect(),
    }
}

/// His Rulesync as the owner runs it: his roots after the layer, `--global`, a fake `HOME`.
fn his_run(machine: &Machine, runtime: &Runtime, his: &Path, clients: &[Client]) {
    let cwd = machine.root.join("his-cwd");
    fs::create_dir_all(&cwd).unwrap();
    fs::write(cwd.join("rulesync.jsonc"), CONFIG).unwrap();
    for &client in clients {
        generate(
            &machine.platform,
            runtime,
            &GenerateRequest {
                client,
                features: &[Feature::Rules, Feature::Skills],
                checkout: &cwd,
                input_roots: &[machine.layer(), his.to_owned()],
                scratch: &machine.home(),
            },
        )
        .unwrap();
    }
}

type States = BTreeMap<(Client, ItemKind, String), ItemState>;

fn states(statuses: &[ade_core::homes::layer::check::ItemStatus]) -> States {
    statuses
        .iter()
        .map(|status| {
            (
                (status.client, status.item.kind, status.item.name.clone()),
                status.state,
            )
        })
        .collect()
}

#[test]
fn the_layer_is_built_checked_updated_and_its_removed_items_listed() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let machine = Machine::new();
    let git = RunnerGit(&machine.runner);
    let repo = SourceRepo::open(&*machine.paths, &git).unwrap();
    let first = repo.revise(&layer_change("Team body one")).unwrap();
    let fs_ = machine.fs();
    let builder = LayerBuilder {
        paths: &*machine.paths,
        fs: &fs_,
        source: &repo,
    };

    // The layer holds the non-root rules and the skills, never `mcp.jsonc`, and every rule starts
    // its body with the marker of its revision.
    let built = builder.build(&first, &Selection::All).unwrap();
    assert_eq!(built.items, items(&["team"], &["demo", "extra"]));
    assert_eq!(built.root_rules, ["overview"]);
    assert!(built.removed.is_empty(), "{:?}", built.removed);
    assert!(
        built.cleanup_failures.is_empty(),
        "{:?}",
        built.cleanup_failures
    );
    assert_eq!(
        names(&machine.layer()),
        ["rules", "skills"].map(String::from).into()
    );
    let team = fs::read_to_string(machine.layer().join("rules/team.md")).unwrap();
    assert!(
        team.contains(&format!("---\n{}\nTeam body one\n", marker("team", &first))),
        "{team}"
    );
    assert_eq!(
        fs::read_to_string(machine.layer().join("skills/demo/helper.sh")).unwrap(),
        "echo x\n"
    );
    assert!(!machine.layer().join("mcp.jsonc").exists());
    assert!(!machine.layer().with_extension("next").exists());
    StateStore {
        paths: &*machine.paths,
        fs: &fs_,
    }
    .record_build(&built)
    .unwrap();

    // His Rulesync folder: three targets, his own skill named like one of ADE's, and a Qwen home
    // that is reached only through a link.
    let dir = rulesync_folder(&machine, absolute_roots);
    let his_tree = dir.join(".rulesync");
    write(
        &his_tree.join("rules/his-root.md"),
        "---\nroot: true\ntargets: [\"*\"]\ndescription: His root\nglobs: [\"**/*\"]\n---\nHIS ROOT BODY\n",
    );
    write(
        &his_tree.join("skills/extra/SKILL.md"),
        "---\nname: extra\ndescription: His extra\n---\nOWNER extra\n",
    );
    write(
        &dir.join("rulesync.jsonc"),
        &format!(
            r#"{{ "targets": ["claudecode", "codexcli", "qwencode"], "features": ["rules", "skills"],
                "delete": false, "inputRoots": ["{}"] }}"#,
            his_tree.display()
        ),
    );
    fs::remove_dir_all(dir.join("second")).unwrap();
    let elsewhere = machine.root.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    link_directory(&elsewhere, &machine.home().join(".qwen")).unwrap();

    let runtime = Runtime::new(on_path("node"), package_dir());
    let checker = Checker {
        platform: &machine.platform,
        fs: &fs_,
        runtime: &runtime,
    };
    let source = LayerSource::read(&fs_, &dir).unwrap();
    let roots = [OwnerRoot {
        tree: his_tree.clone(),
        approved: dir.clone(),
    }];
    let check = |revision: &str, held: &LayerItems| {
        checker
            .check(&CheckRequest {
                layer: &machine.layer(),
                revision,
                items: held,
                source: &source,
                owner_roots: &roots,
                user_home: &machine.home(),
            })
            .unwrap()
    };
    let state_of = |client, kind, name: &str| (client, kind, name.to_owned());
    let (claude, codex, qwen) = (Client::ClaudeCode, Client::Codex, Client::QwenCode);
    let (rule, skill) = (ItemKind::Rule, ItemKind::Skill);

    // Before his run: nothing is generated yet, so everything he would write is `missing`, an
    // item he defines is his, and the home behind a link is `unverified`.
    let before = check(&first, &built.items);
    let waiting = states(&before.statuses);
    assert_eq!(
        waiting[&state_of(claude, skill, "demo")],
        ItemState::Missing
    );
    assert_eq!(waiting[&state_of(codex, rule, "team")], ItemState::Missing);
    assert_eq!(
        waiting[&state_of(claude, skill, "extra")],
        ItemState::Changed(ChangedBy::Owner)
    );
    assert_eq!(
        waiting[&state_of(qwen, skill, "demo")],
        ItemState::Unverified(Unverified::Link)
    );

    // After his run, with the pinned Rulesync as he would run it.
    his_run(&machine, &runtime, &his_tree, &[claude, codex]);
    let present = check(&first, &built.items);
    let after = states(&present.statuses);
    let expected: States = [
        ((claude, rule, "team"), ItemState::Present),
        ((claude, skill, "demo"), ItemState::Present),
        (
            (claude, skill, "extra"),
            ItemState::Changed(ChangedBy::Owner),
        ),
        ((codex, rule, "team"), ItemState::Present),
        ((codex, skill, "demo"), ItemState::Present),
        (
            (codex, skill, "extra"),
            ItemState::Changed(ChangedBy::Owner),
        ),
        (
            (qwen, rule, "team"),
            ItemState::Unverified(Unverified::Link),
        ),
        (
            (qwen, skill, "demo"),
            ItemState::Unverified(Unverified::Link),
        ),
        ((qwen, skill, "extra"), ItemState::Changed(ChangedBy::Owner)),
    ]
    .into_iter()
    .map(|((client, kind, name), state)| ((client, kind, name.to_owned()), state))
    .collect();
    assert_eq!(after, expected);
    // His skill is what his home holds, and the Codex `AGENTS.md` carries the marker of the
    // current revision.
    let home = machine.home();
    assert!(
        fs::read_to_string(home.join(".claude/skills/extra/SKILL.md"))
            .unwrap()
            .contains("OWNER extra")
    );
    assert!(
        fs::read_to_string(home.join(".codex/AGENTS.md"))
            .unwrap()
            .lines()
            .any(|line| line == marker("team", &first))
    );

    // A skill his run did not generate reports `missing`.
    fs::remove_dir_all(home.join(".claude/skills/demo")).unwrap();
    let gone = states(&check(&first, &built.items).statuses);
    assert_eq!(gone[&state_of(claude, skill, "demo")], ItemState::Missing);
    assert_eq!(gone[&state_of(codex, skill, "demo")], ItemState::Present);

    // A new revision: his homes still hold the old marker and the old rule file until his next
    // run.
    let second = repo.revise(&layer_change("Team body two")).unwrap();
    assert_ne!(first, second);
    let rebuilt = builder.build(&second, &Selection::All).unwrap();
    assert!(rebuilt.removed.is_empty());
    let stale = states(&check(&second, &rebuilt.items).statuses);
    assert_eq!(
        stale[&state_of(codex, rule, "team")],
        ItemState::Changed(ChangedBy::Revision)
    );
    assert_eq!(
        stale[&state_of(claude, rule, "team")],
        ItemState::Changed(ChangedBy::Content)
    );
    his_run(&machine, &runtime, &his_tree, &[claude, codex]);
    let current = states(&check(&second, &rebuilt.items).statuses);
    for key in [
        state_of(codex, rule, "team"),
        state_of(claude, rule, "team"),
        state_of(claude, skill, "demo"),
        state_of(codex, skill, "demo"),
    ] {
        assert_eq!(current[&key], ItemState::Present, "{key:?}");
    }

    // A skill turned off leaves the layer, and its generated copy stays in his homes: his
    // Rulesync runs with `delete: false`. The dialog lists it.
    let narrowed = builder
        .build(&second, &Selection::Only(items(&["team"], &["extra"])))
        .unwrap();
    assert_eq!(narrowed.removed, items(&[], &["demo"]));
    assert!(!machine.layer().join("skills/demo").exists());
    his_run(&machine, &runtime, &his_tree, &[claude, codex]);
    assert!(home.join(".claude/skills/demo/SKILL.md").exists());
    let remaining = leftovers(&fs_, &home, &[claude, codex], &narrowed.removed);
    let listed: BTreeSet<PathBuf> = remaining
        .iter()
        .map(|remnant| remnant.path.clone())
        .collect();
    assert_eq!(
        listed,
        [
            home.join(".claude/skills/demo"),
            home.join(".agents/skills/demo")
        ]
        .into()
    );
    assert!(remaining.iter().all(|remnant| !remnant.folded));
    let upon = disable(
        &*machine.paths,
        &fs_,
        &check(&second, &narrowed.items).statuses,
    )
    .unwrap();
    assert!(upon.remnants.iter().any(|remnant| remnant.item
        == LayerItem {
            kind: rule,
            name: "team".into()
        }));
    assert_eq!(fs::read_dir(machine.layer()).unwrap().count(), 0);
    // The rules his run wrote stay too: nothing of his homes was removed by ADE.
    assert!(home.join(".claude/rules/team.md").exists());
}

#[test]
fn a_layer_never_follows_a_link_and_the_live_folder_is_never_a_link() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let machine = Machine::new();
    let elsewhere = machine.root.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::create_dir_all(machine.layer().parent().unwrap()).unwrap();
    link_directory(&elsewhere, &machine.layer()).unwrap();
    let error = disable(&*machine.paths, &machine.fs(), &[]).unwrap_err();
    assert_eq!(error.reason, ade_core::homes::Reason::Link);
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
}
