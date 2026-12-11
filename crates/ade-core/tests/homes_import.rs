//! S11-e acceptance (docs/contracts/homes.md section 5 and the S11-e row of section 7): the generic
//! import of existing homes. Fixtures are synthetic; nothing here reads an owner's home. The
//! importer needs Git for ADE's source repository, so these run on Linux only, as the other
//! fixtures that supervise real processes do.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use ade_core::{
    git::{GitRunner, refresh_git},
    homes::{
        Client, RecordingFs, StdFs,
        detect::{self, DetectInput, Detection},
        import::{
            Approval, Catalogue, Code, Home, ImportError, Selection, SkipWhy, Transport,
            has_rulesync_hint, inventory, prepare,
        },
        rows::{HOOKS_LOCK, HomeClass, HomeSpec},
        source::{RefusedWhy, RunnerGit, SourceRepo},
    },
    store::UnitKind,
};
use ade_platform::{Environment, Paths, PlatformConfig, fake::test_paths, fixture_fs};
use tempfile::TempDir;
use uuid::Uuid;

struct World {
    _dir: TempDir,
    paths: Arc<dyn Paths>,
    runner: GitRunner,
    fs: RecordingFs<StdFs>,
}

fn on_path(program: &str) -> PathBuf {
    let path = std::env::var_os("PATH").expect("a PATH");
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("{program} on the runner's PATH"))
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let suffix = format!("i{}", &Uuid::now_v7().simple().to_string()[20..]);
        let paths = test_paths(&root, &suffix).unwrap();
        fs::create_dir_all(paths.home()).unwrap();
        let platform = Arc::new(
            ade_platform::native(PlatformConfig {
                root_override: Some(root),
                instance_suffix: Some(suffix),
                paths_override: Some(Arc::clone(&paths)),
                ..PlatformConfig::default()
            })
            .unwrap(),
        );
        let runner = GitRunner::new(platform, Arc::new(Mutex::new(UnitKind::Unknown)));
        let mut env = Environment::new();
        env.set("PATH", std::env::var_os("PATH").unwrap());
        env.set("HOME", paths.home());
        refresh_git(&runner, paths.home(), Some(on_path("git")), env).unwrap();
        let fs = RecordingFs::new(StdFs::new(Arc::clone(&paths)));
        World {
            _dir: dir,
            paths,
            runner,
            fs,
        }
    }

    fn home(&self) -> PathBuf {
        self.paths.home().to_owned()
    }
}

fn put(root: &Path, rel: &str, text: &str) -> PathBuf {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

fn link_dir(target: &Path, link: &Path) {
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    fixture_fs::link_directory(target, link).unwrap();
}

fn link_file(target: &Path, link: &Path) {
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    fixture_fs::link_file(target, link).unwrap();
}

fn efforts(_model: Option<&str>) -> Vec<String> {
    ["low", "medium", "high"].map(str::to_owned).to_vec()
}

fn catalogue_ids() -> BTreeSet<String> {
    BTreeSet::from(["alpha".to_owned()])
}

struct Case<'a> {
    world: &'a World,
    client: Client,
    home: PathBuf,
    roots: Vec<PathBuf>,
    detection: Detection,
    in_home: bool,
}

impl<'a> Case<'a> {
    fn new(world: &'a World, client: Client, home: &Path) -> Self {
        Case {
            world,
            client,
            home: home.to_owned(),
            roots: Vec::new(),
            detection: Detection::default(),
            in_home: false,
        }
    }

    fn request<'b>(&'b self, user_home: &'b Path) -> Home<'b> {
        Home {
            fs: &self.world.fs,
            client: self.client,
            home: &self.home,
            user_home,
            claude_json_in_home: self.in_home,
            approved_roots: &self.roots,
            detection: &self.detection,
        }
    }
}

fn everything(skills: &[&str], rules: &[&str], root_rules: bool) -> Selection {
    Selection {
        root_rules,
        rules: rules.iter().map(|name| (*name).to_owned()).collect(),
        skills: skills.iter().map(|name| (*name).to_owned()).collect(),
        shared_skills: Vec::new(),
        workspace_mcp: None,
        settings: true,
    }
}

/// Everything ADE's source repository ever held and holds: the working tree and the whole history.
fn source_text(dir: &Path) -> String {
    let mut text = String::new();
    let history = Command::new(on_path("git"))
        .args(["-C"])
        .arg(dir)
        .args(["log", "--all", "-p", "--format=%B%n%an%n%ae"])
        .output()
        .unwrap();
    text.push_str(&String::from_utf8_lossy(&history.stdout));
    fn walk(dir: &Path, text: &mut String) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name().is_some_and(|name| name == ".git") {
                continue;
            }
            if path.is_dir() {
                walk(&path, text);
            } else {
                text.push_str(&String::from_utf8_lossy(&fs::read(&path).unwrap()));
            }
        }
    }
    walk(dir, &mut text);
    text
}

fn has_link(dir: &Path) -> bool {
    fs::read_dir(dir).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        let meta = fs::symlink_metadata(&path).unwrap();
        meta.is_symlink()
            || (meta.is_dir()
                && path.file_name() != Some(std::ffi::OsStr::new(".git"))
                && has_link(&path))
    })
}

const CANARIES: [&str; 9] = [
    "canary1111",
    "canary2222",
    "canary3333",
    "canary4444",
    "canary5555",
    "canary6666",
    "canary7777",
    "canary8888",
    "canary9999",
];

fn assert_no_canary(surface: &str, what: &str) {
    for canary in CANARIES {
        assert!(!surface.contains(canary), "{canary} reached {what}");
    }
}

#[test]
fn canary_secrets_of_mixed_claude_and_codex_homes_never_reach_the_preview_the_source_or_the_errors()
{
    if std::env::consts::OS != "linux" {
        return;
    }
    let world = World::new();
    let user = world.home();
    let git = RunnerGit(&world.runner);
    let repo = SourceRepo::open(&*world.paths, &git).unwrap();
    let servers = catalogue_ids();
    let catalogue = Catalogue {
        servers: &servers,
        efforts: &efforts,
    };
    let mut surfaces = String::new();

    // Claude Code: canaries under environment, headers, auth keys, hooks and account state.
    let claude = user.join(".claude");
    put(
        &claude,
        "settings.json",
        r#"{"showTurnDuration": true, "env": {"API_KEY": "canary1111"},
            "apiKeyHelper": "echo canary4444",
            "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "echo canary4444"}]}]}}"#,
    );
    put(
        &user,
        ".claude.json",
        r#"{"oauthAccount": {"emailAddress": "canary5555"},
            "mcpServers": {
              "alpha": {"type": "http", "url": "https://example.invalid/mcp",
                        "headers": {"Authorization": "Bearer canary2222"}},
              "mine": {"command": "node", "args": ["canary9999"], "env": {"TOKEN": "canary1111"}},
              "viaauth": {"type": "sse", "url": "https://x.invalid", "auth": {"token": "canary3333"}}
            }}"#,
    );
    put(&claude, "CLAUDE.md", "Root rule body\n");
    put(&claude, "rules/a.md", "Rule a\n");
    put(
        &claude,
        "skills/demo/SKILL.md",
        "---\nname: demo\ndescription: Demo\n---\nbody\n",
    );
    let case = Case::new(&world, Client::ClaudeCode, &claude);
    let request = case.request(&user);
    let found = inventory(&request).unwrap();
    surfaces.push_str(&format!("{found:?}"));
    let preview = prepare(
        &request,
        &everything(&["demo"], &["a.md"], true),
        &catalogue,
        &repo,
    )
    .unwrap();
    surfaces.push_str(&format!("{preview:?}"));
    assert_eq!(preview.settings.show_turn_duration, Some(true));
    let kept: Vec<_> = preview
        .settings
        .mcp
        .iter()
        .map(|entry| {
            (
                entry.label.as_str(),
                entry.transport,
                entry.catalogue_id.is_some(),
            )
        })
        .collect();
    assert_eq!(
        kept,
        [
            ("alpha", Transport::Http, true),
            ("Imported server 1", Transport::Stdio, false),
            ("Imported server 2", Transport::Sse, false),
        ]
    );
    let imported = preview
        .commit(&world.fs, &repo, &Approval::all_new(&preview))
        .unwrap();
    surfaces.push_str(&format!("{imported:?}"));
    assert!(imported.revision.is_some());
    assert_eq!(
        imported.copied,
        ["rules/a.md", "rules/claude-md.md", "skills/demo"]
    );

    // Codex: canaries in the TOML tables, with the effort and the summary the file names.
    let codex = user.join(".codex");
    put(
        &codex,
        "config.toml",
        r#"model = "gpt-test"
model_reasoning_effort = "high"
model_reasoning_summary = "concise"
[mcp_servers.alpha]
url = "https://example.invalid/mcp"
bearer_token_env_var = "canary7777"
http_headers = { Authorization = "canary6666" }
[mcp_servers.local]
command = "run"
args = ["canary9999"]
env = { TOKEN = "canary6666" }
"#,
    );
    put(&codex, "AGENTS.md", "Codex rules\n");
    let case = Case::new(&world, Client::Codex, &codex);
    let request = case.request(&user);
    let preview = prepare(&request, &everything(&[], &[], true), &catalogue, &repo).unwrap();
    surfaces.push_str(&format!("{preview:?}"));
    assert_eq!(
        preview.settings.model_reasoning_effort.as_deref(),
        Some("high")
    );
    assert_eq!(
        preview.settings.model_reasoning_summary.as_deref(),
        Some("concise")
    );
    let kept: Vec<_> = preview
        .settings
        .mcp
        .iter()
        .map(|entry| (entry.label.as_str(), entry.transport))
        .collect();
    assert_eq!(
        kept,
        [
            ("alpha", Transport::Http),
            ("Imported server 1", Transport::Stdio)
        ]
    );
    // Only the approved servers are kept.
    let mut approval = Approval::all_new(&preview);
    approval.mcp = BTreeSet::from(["alpha".to_owned()]);
    let imported = preview.commit(&world.fs, &repo, &approval).unwrap();
    assert_eq!(imported.settings.mcp.len(), 1);
    surfaces.push_str(&format!("{imported:?}"));

    // Malformed files with a canary on the malformed line itself: a code and a file name, no text.
    let bad = user.join("bad");
    put(
        &bad,
        "settings.json",
        "{\"showTurnDuration\": true,\n \"env\": {\"TOKEN\": \"canary8888\" oops canary8888\n",
    );
    put(&bad, ".claude.json", "{ canary8888 }");
    let mut case = Case::new(&world, Client::ClaudeCode, &bad);
    case.in_home = true;
    let request = case.request(&user);
    let preview = prepare(&request, &everything(&[], &[], false), &catalogue, &repo).unwrap();
    surfaces.push_str(&format!("{preview:?}"));
    let problems: Vec<_> = preview
        .problems
        .iter()
        .map(|problem| (problem.file.as_str(), problem.code))
        .collect();
    assert_eq!(
        problems,
        [
            ("settings.json", Code::Invalid),
            (".claude.json", Code::Invalid)
        ]
    );
    let bad_codex = user.join("bad-codex");
    put(
        &bad_codex,
        "config.toml",
        "token = \"canary8888\nmodel_reasoning_effort = high canary8888\n",
    );
    let case = Case::new(&world, Client::Codex, &bad_codex);
    let request = case.request(&user);
    let preview = prepare(&request, &everything(&[], &[], false), &catalogue, &repo).unwrap();
    surfaces.push_str(&format!("{preview:?}"));
    assert_eq!(preview.problems.len(), 1);
    // A path that fails the allowlist gives an error that also carries no input text.
    let error = prepare(
        &request,
        &Selection {
            skills: vec!["../canary8888".to_owned()],
            ..Selection::default()
        },
        &catalogue,
        &repo,
    )
    .unwrap_err();
    assert_eq!(error.code, Code::NotAllowlisted);

    assert_no_canary(&surfaces, "a preview, an inventory or an import result");
    let stored = source_text(repo.dir());
    assert_no_canary(&stored, "ADE's source or its history");
    assert!(stored.contains("Root rule body") && stored.contains("name: demo"));
}

#[test]
fn a_skill_with_an_env_file_and_a_link_to_a_credential_file_opens_and_copies_neither_and_lists_both()
 {
    if std::env::consts::OS != "linux" {
        return;
    }
    let world = World::new();
    let user = world.home();
    let git = RunnerGit(&world.runner);
    let repo = SourceRepo::open(&*world.paths, &git).unwrap();
    let servers = BTreeSet::new();
    let catalogue = Catalogue {
        servers: &servers,
        efforts: &efforts,
    };
    let claude = user.join(".claude");
    let credentials = put(&claude, ".credentials.json", "canary3333");
    put(
        &claude,
        "skills/demo/SKILL.md",
        "---\nname: demo\n---\nbody\n",
    );
    put(&claude, "skills/demo/lib/helper.sh", "echo ok\n");
    put(&claude, "skills/demo/.env", "TOKEN=canary1111\n");
    put(&claude, "skills/demo/.env.local", "TOKEN=canary1111\n");
    put(&claude, "skills/demo/lib/id_rsa", "canary2222");
    link_file(&credentials, &claude.join("skills/demo/notes.md"));
    link_file(
        &claude.join("skills/demo/SKILL.md"),
        &claude.join("skills/demo/alias.md"),
    );
    link_dir(&user.join(".ssh"), &claude.join("skills/demo/keys"));

    let case = Case::new(&world, Client::ClaudeCode, &claude);
    let request = case.request(&user);
    let preview = prepare(
        &request,
        &Selection {
            skills: vec!["demo".to_owned()],
            ..Selection::default()
        },
        &catalogue,
        &repo,
    )
    .unwrap();
    let skill = &preview.skills[0];
    let copied: Vec<&str> = skill.files.iter().map(|file| file.name.as_str()).collect();
    assert_eq!(copied, ["SKILL.md", "lib/helper.sh"]);
    let listed: BTreeSet<&str> = skill
        .skipped
        .iter()
        .map(|entry| entry.item.as_str())
        .collect();
    assert_eq!(
        listed,
        BTreeSet::from([
            "skills/demo/.env",
            "skills/demo/.env.local",
            "skills/demo/alias.md",
            "skills/demo/keys",
            "skills/demo/lib/id_rsa",
            "skills/demo/notes.md",
        ])
    );
    for entry in &skill.skipped {
        let credential = matches!(&entry.why, SkipWhy::Refused(RefusedWhy::Credential(_)));
        let link = matches!(&entry.why, SkipWhy::Refused(RefusedWhy::Link));
        assert!(credential || link, "{entry:?}");
    }

    let imported = preview
        .commit(&world.fs, &repo, &Approval::all_new(&preview))
        .unwrap();
    assert!(imported.revision.is_some());

    // File-access trace: nothing of the credential files was opened, whatever name led to it.
    for opened in world.fs.opened() {
        let name = opened.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(".env")
                && name != ".credentials.json"
                && name != "id_rsa"
                && name != "notes.md"
                && name != "alias.md",
            "opened {}",
            opened.display()
        );
    }
    let stored = source_text(repo.dir());
    assert_no_canary(&stored, "ADE's source or its history");
    let tree = repo.dir().join(".rulesync/skills/demo");
    assert!(tree.join("SKILL.md").is_file() && tree.join("lib/helper.sh").is_file());
    for name in [
        ".env",
        ".env.local",
        "notes.md",
        "alias.md",
        "keys",
        "lib/id_rsa",
    ] {
        assert!(
            fs::symlink_metadata(tree.join(name)).is_err(),
            "{name} was copied"
        );
    }
}

#[test]
fn the_importer_opens_only_the_files_of_the_allowlist_once_each() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let world = World::new();
    let user = world.home();
    let git = RunnerGit(&world.runner);
    let repo = SourceRepo::open(&*world.paths, &git).unwrap();
    let servers = catalogue_ids();
    let catalogue = Catalogue {
        servers: &servers,
        efforts: &efforts,
    };
    let claude = user.join(".claude");
    let mut expected = BTreeSet::new();
    let mut want = |path: PathBuf| {
        expected.insert(path.canonicalize().unwrap());
    };
    want(put(&claude, "CLAUDE.md", "root\n"));
    want(put(&claude, "rules/a.md", "a\n"));
    want(put(
        &claude,
        "settings.json",
        "{\"showTurnDuration\": false}",
    ));
    want(put(&user, ".claude.json", "{}"));
    want(put(
        &claude,
        "skills/demo/SKILL.md",
        "---\nname: demo\n---\nbody\n",
    ));
    want(put(&claude, "skills/demo/helper.sh", "echo\n"));
    want(put(&claude, "skills/demo/nested/deep/data.txt", "data\n"));
    // Present, never selected or never on the allowlist.
    put(&claude, "rules/b.md", "b\n");
    put(&claude, "skills/other/SKILL.md", "---\nname: other\n---\n");
    put(&claude, "settings.local.json", "{}");
    put(&claude, ".credentials.json", "canary3333");
    put(&claude, "history.jsonl", "{}");
    put(&claude, "projects/p/session.jsonl", "{}");
    put(&claude, "todos/t.json", "{}");
    put(&claude, "plugins/x/y.js", "x");
    put(&claude, "statsig/cache", "x");
    put(&claude, ".env", "canary1111");

    let case = Case::new(&world, Client::ClaudeCode, &claude);
    let request = case.request(&user);
    let found = inventory(&request).unwrap();
    assert!(world.fs.opened().is_empty(), "the inventory opened a file");
    assert_eq!(
        found
            .rules
            .iter()
            .map(|rule| rule.name.as_str())
            .collect::<Vec<_>>(),
        ["a.md", "b.md"]
    );
    assert_eq!(
        found
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>(),
        ["demo", "other"]
    );
    let preview = prepare(
        &request,
        &everything(&["demo"], &["a.md"], true),
        &catalogue,
        &repo,
    )
    .unwrap();
    preview
        .commit(&world.fs, &repo, &Approval::all_new(&preview))
        .unwrap();

    let opened: Vec<PathBuf> = world
        .fs
        .opened()
        .into_iter()
        .filter(|path| !path.starts_with(repo.dir()))
        .map(|path| path.canonicalize().unwrap())
        .collect();
    let distinct: BTreeSet<PathBuf> = opened.iter().cloned().collect();
    assert_eq!(
        opened.len(),
        distinct.len(),
        "a file was opened twice: {opened:?}"
    );
    assert_eq!(distinct, expected);
}

#[test]
fn a_linked_home_of_another_manager_is_imported_and_boots_with_the_manager_absent() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let world = World::new();
    let user = world.home();
    let git = RunnerGit(&world.runner);
    let repo = SourceRepo::open(&*world.paths, &git).unwrap();
    let servers = BTreeSet::new();
    let catalogue = Catalogue {
        servers: &servers,
        efforts: &efforts,
    };
    // The plain home holds the files; the manager's profile links to them and holds its own.
    let plain = user.join(".claude");
    put(&plain, "CLAUDE.md", "Plain rules\n");
    put(&plain, "rules/shared.md", "Shared rule\n");
    put(
        &plain,
        "skills/linked/SKILL.md",
        "---\nname: linked\n---\nlinked body\n",
    );
    let profile = user.join("manager/claude1");
    link_dir(&plain.join("skills"), &profile.join("skills"));
    link_dir(&plain.join("rules"), &profile.join("rules"));
    link_file(&plain.join("CLAUDE.md"), &profile.join("CLAUDE.md"));
    put(&profile, "settings.json", "{\"showTurnDuration\": true}");
    put(&profile, "skills-own/ignored.txt", "x");
    // A link that leaves every approved root, and one to a credential file.
    let outside = user.join("elsewhere");
    put(&outside, "skills/stray/SKILL.md", "stray\n");
    put(&outside, "secret.md", "canary1111");
    let credentials = put(&outside, ".credentials.json", "canary3333");
    let second = user.join("manager/claude2");
    link_dir(&outside.join("skills/stray"), &second.join("skills/stray"));
    link_file(&outside.join("secret.md"), &second.join("CLAUDE.md"));
    put(&second, "rules/own.md", "own\n");
    link_file(&credentials, &second.join("rules/cred.md"));
    link_file(&outside.join("secret.md"), &second.join("rules/out.md"));

    // Approved roots: the plain home. The profile is read through its links.
    let mut case = Case::new(&world, Client::ClaudeCode, &profile);
    case.roots = vec![plain.clone()];
    let request = case.request(&user);
    let found = inventory(&request).unwrap();
    let root = found.root_rules.as_ref().expect("CLAUDE.md is offered");
    let link = root.link.as_ref().expect("shown as a link");
    assert_eq!(link.target, plain.join("CLAUDE.md").canonicalize().unwrap());
    assert!(!link.dangling);
    assert_eq!(
        found
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>(),
        ["linked"]
    );
    assert_eq!(
        found
            .rules
            .iter()
            .map(|rule| rule.name.as_str())
            .collect::<Vec<_>>(),
        ["shared.md"]
    );
    assert!(found.skipped.is_empty(), "{:?}", found.skipped);

    let preview = prepare(
        &request,
        &everything(&["linked"], &["shared.md"], true),
        &catalogue,
        &repo,
    )
    .unwrap();
    assert!(
        preview.skipped.is_empty() && preview.problems.is_empty(),
        "{preview:?}"
    );
    let imported = preview
        .commit(&world.fs, &repo, &Approval::all_new(&preview))
        .unwrap();
    assert!(imported.revision.is_some());

    // The manager and the plain home go away: the source stands alone, with no link to either.
    fs::remove_dir_all(&profile).unwrap();
    fs::remove_dir_all(&plain).unwrap();
    let tree = repo.dir().join(".rulesync");
    assert_eq!(
        fs::read_to_string(tree.join("skills/linked/SKILL.md")).unwrap(),
        "---\nname: linked\n---\nlinked body\n"
    );
    assert_eq!(
        fs::read_to_string(tree.join("rules/shared.md")).unwrap(),
        "Shared rule\n"
    );
    assert_eq!(
        fs::read_to_string(tree.join("rules/claude-md.md")).unwrap(),
        "Plain rules\n"
    );
    assert!(!has_link(&tree));
    let revision = repo.head().unwrap();
    let checkout = world.paths.dirs().state.join("boot-check");
    repo.checkout(&revision, &checkout).unwrap();
    assert!(checkout.join(".rulesync/skills/linked/SKILL.md").is_file());
    repo.release(&checkout).unwrap();

    // The second profile: links out of the approved roots are skipped and listed, never opened.
    let mut case = Case::new(&world, Client::ClaudeCode, &second);
    case.roots = vec![user.join(".claude-none")];
    let request = case.request(&user);
    let found = inventory(&request).unwrap();
    assert!(found.root_rules.is_none() && found.skills.is_empty());
    let listed: BTreeSet<(&str, bool)> = found
        .skipped
        .iter()
        .map(|entry| (entry.item.as_str(), entry.why == SkipWhy::OutsideRoots))
        .collect();
    assert!(listed.contains(&("CLAUDE.md", true)), "{listed:?}");
    assert!(listed.contains(&("skills/stray", true)), "{listed:?}");
    assert!(listed.contains(&("rules/cred.md", false)), "{listed:?}");
    assert!(listed.contains(&("rules/out.md", true)), "{listed:?}");
    assert_eq!(
        found
            .rules
            .iter()
            .map(|rule| rule.name.as_str())
            .collect::<Vec<_>>(),
        ["own.md"]
    );
    let before = world.fs.opened().len();
    let preview = prepare(
        &request,
        &everything(&["stray"], &["cred.md", "out.md"], true),
        &catalogue,
        &repo,
    )
    .unwrap();
    assert_eq!(world.fs.opened().len(), before, "a refused link was opened");
    assert!(preview.rules.is_empty() && preview.skills.is_empty());
    assert_eq!(preview.skipped.len(), 4, "{:?}", preview.skipped);
}

#[test]
fn a_home_with_a_rulesync_hint_is_not_offered_and_one_without_is() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let world = World::new();
    let user = world.home();
    let git = RunnerGit(&world.runner);
    let repo = SourceRepo::open(&*world.paths, &git).unwrap();
    let servers = BTreeSet::new();
    let catalogue = Catalogue {
        servers: &servers,
        efforts: &efforts,
    };
    // A Rulesync source naming Claude Code, a plain home it writes into, and a profile linked to it.
    put(
        &user,
        ".config/rulesync/rulesync.jsonc",
        r#"{ "targets": ["claudecode"], "features": ["rules", "skills"], "delete": false }"#,
    );
    put(
        &user,
        ".config/rulesync/.rulesync/rules/overview.md",
        "rule\n",
    );
    let plain = user.join(".claude");
    put(&plain, "CLAUDE.md", "plain\n");
    put(&plain, "skills/s1/SKILL.md", "---\nname: s1\n---\n");
    let profile = user.join("manager/claude1");
    link_dir(&plain.join("skills"), &profile.join("skills"));
    // A home with the fence line, one with the hooks lock file, and a hand-made home with neither.
    let fenced = user.join("fenced");
    put(&fenced, "CLAUDE.md", &format!("{}\ntext\n", detect::FENCE));
    let locked = user.join("locked");
    put(&locked, "settings.json", "{}");
    put(&locked, HOOKS_LOCK, "{}");
    let mine = user.join("claude-work");
    put(&mine, "CLAUDE.md", "mine\n");
    put(&mine, "skills/own/SKILL.md", "---\nname: own\n---\n");

    let spec = |root: &Path, class| HomeSpec {
        client: Client::ClaudeCode,
        class,
        root: root.to_owned(),
        user_home: user.clone(),
    };
    let homes = [
        spec(&plain, HomeClass::AdoptedPlain),
        spec(&profile, HomeClass::AdoptedOther),
        spec(&fenced, HomeClass::AdoptedOther),
        spec(&locked, HomeClass::AdoptedOther),
        spec(&mine, HomeClass::AdoptedOther),
    ];
    let detection = detect::detect(&DetectInput {
        fs: &world.fs,
        user_home: &user,
        xdg_config_home: None,
        extra_source_dirs: &[],
        homes: &homes,
        manifests: &[],
    });
    let selection = everything(&[], &[], true);
    for (home, hinted) in [
        (&plain, true),
        (&profile, true),
        (&fenced, true),
        (&locked, true),
        (&mine, false),
    ] {
        let mut case = Case::new(&world, Client::ClaudeCode, home);
        case.detection = detection.clone();
        case.roots = vec![plain.clone()];
        let request = case.request(&user);
        assert_eq!(
            has_rulesync_hint(&world.fs, &detection, home),
            hinted,
            "{home:?}"
        );
        let found = inventory(&request);
        let prepared = prepare(&request, &selection, &catalogue, &repo);
        if hinted {
            let expected = ImportError::new(Code::RulesyncSource, home.to_string_lossy());
            assert_eq!(found.unwrap_err(), expected);
            assert_eq!(prepared.unwrap_err(), expected);
        } else {
            assert!(found.is_ok() && prepared.is_ok());
        }
    }
}

#[test]
fn other_clients_and_collisions_are_refused_and_nothing_is_written() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let world = World::new();
    let user = world.home();
    let git = RunnerGit(&world.runner);
    let repo = SourceRepo::open(&*world.paths, &git).unwrap();
    let servers = BTreeSet::new();
    let catalogue = Catalogue {
        servers: &servers,
        efforts: &efforts,
    };
    let qwen = user.join(".qwen");
    put(&qwen, "QWEN.md", "q\n");
    let case = Case::new(&world, Client::QwenCode, &qwen);
    let request = case.request(&user);
    assert_eq!(
        inventory(&request).unwrap_err().code,
        Code::UnsupportedClient
    );

    let claude = user.join(".claude");
    put(
        &claude,
        "skills/demo/SKILL.md",
        "---\nname: demo\n---\nfirst\n",
    );
    put(&claude, "skills/demo/old.txt", "old\n");
    let case = Case::new(&world, Client::ClaudeCode, &claude);
    let request = case.request(&user);
    let selection = Selection {
        skills: vec!["demo".to_owned()],
        ..Selection::default()
    };
    let first = prepare(&request, &selection, &catalogue, &repo).unwrap();
    first
        .commit(&world.fs, &repo, &Approval::all_new(&first))
        .unwrap();
    let head = repo.head().unwrap();

    // The same skill again, changed: it collides, and without the owner's word nothing happens.
    fs::remove_file(claude.join("skills/demo/old.txt")).unwrap();
    put(
        &claude,
        "skills/demo/SKILL.md",
        "---\nname: demo\n---\nsecond\n",
    );
    let second = prepare(&request, &selection, &catalogue, &repo).unwrap();
    assert!(second.skills[0].collides);
    assert!(Approval::all_new(&second).items.is_empty());
    let mut approval = Approval::all_new(&second);
    approval.items.insert("skills/demo".to_owned());
    let error = second.commit(&world.fs, &repo, &approval).unwrap_err();
    assert_eq!(error, ImportError::new(Code::Collision, "skills/demo"));
    assert_eq!(repo.head().unwrap(), head);
    // An item that is not in the preview is refused too.
    approval.items.insert("rules/nothing.md".to_owned());
    assert_eq!(
        second.commit(&world.fs, &repo, &approval).unwrap_err().code,
        Code::NotAllowlisted
    );
    // With the replacement approved, the old folder is replaced whole.
    let mut approval = Approval::all_new(&second);
    approval.items.insert("skills/demo".to_owned());
    approval.replace.insert("skills/demo".to_owned());
    let imported = second.commit(&world.fs, &repo, &approval).unwrap();
    assert_ne!(imported.revision.unwrap(), head);
    let tree = repo.dir().join(".rulesync/skills/demo");
    assert!(
        fs::read_to_string(tree.join("SKILL.md"))
            .unwrap()
            .contains("second")
    );
    assert!(!tree.join("old.txt").exists());
    // Nothing of any client home changed: the importer wrote only into the source.
    assert!(claude.join("skills/demo/SKILL.md").is_file());
}

#[test]
fn rules_the_source_does_not_take_are_listed_and_a_skill_without_a_skill_file_is_left_out() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let world = World::new();
    let user = world.home();
    let git = RunnerGit(&world.runner);
    let repo = SourceRepo::open(&*world.paths, &git).unwrap();
    let servers = BTreeSet::new();
    let catalogue = Catalogue {
        servers: &servers,
        efforts: &efforts,
    };
    let claude = user.join(".claude");
    put(
        &claude,
        "rules/loop.md",
        "---\nclaudecode:\n  channel: loop\n---\nbody\n",
    );
    put(&claude, "rules/fine.md", "fine\n");
    put(&claude, "skills/bare/readme.txt", "no skill file\n");
    put(
        &claude,
        "skills/task/SKILL.md",
        "---\nname: task\nclaudecode:\n  scheduled-task: true\n---\nbody\n",
    );
    let case = Case::new(&world, Client::ClaudeCode, &claude);
    let request = case.request(&user);
    let preview = prepare(
        &request,
        &everything(&["bare", "task"], &["loop.md", "fine.md"], false),
        &catalogue,
        &repo,
    )
    .unwrap();
    assert_eq!(preview.rules.len(), 1);
    assert!(preview.skills.is_empty());
    let skipped: BTreeSet<&str> = preview
        .skipped
        .iter()
        .map(|entry| entry.item.as_str())
        .collect();
    assert_eq!(
        skipped,
        BTreeSet::from(["rules/loop.md", "skills/bare", "skills/task"])
    );
}
