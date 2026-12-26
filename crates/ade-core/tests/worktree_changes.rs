//! What an agent changed and Git does not have yet (ADE-540, core-ipc.md 4.4.10), read from real
//! repositories over the socket of the built core. The core's `git` is a script here: it runs the
//! real one, and then what the agent does at that moment.

use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

use ade_platform::{IpcStream, Platform, PlatformConfig, fixture_fs};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};
use uuid::Uuid;

const BOUND: Duration = Duration::from_secs(40);
/// The content of every file that must not be shown.
const SECRET: &str = "correct-horse-battery-staple";

struct Client {
    stream: Box<dyn IpcStream>,
    runtime: Runtime,
}

impl Client {
    fn connect(platform: &Platform) -> Self {
        Self::with(platform, &["worktree_changes"])
    }

    fn with(platform: &Platform, wanted: &[&str]) -> Self {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let stream = runtime
            .block_on(platform.ipc.connect(BOUND))
            .expect("the core's socket")
            .stream;
        let mut client = Self { stream, runtime };
        let welcome = client.exchange(&json!({
            "t": "hello", "protocol": {"versions": [1]},
            "client": {"name": "changes-test", "version": "1"},
            "features": wanted
        }));
        let features = welcome["features"].as_array().unwrap();
        for feature in wanted {
            assert!(features.contains(&json!(feature)), "{welcome}");
        }
        client
    }

    fn exchange(&mut self, frame: &Value) -> Value {
        let body = serde_json::to_vec(frame).unwrap();
        let stream = &mut self.stream;
        let reply = self.runtime.block_on(async {
            timeout(BOUND, async {
                let size = u32::try_from(body.len() + 1).unwrap();
                stream.write_u32(size).await?;
                stream.write_u8(0).await?;
                stream.write_all(&body).await?;
                let size = stream.read_u32().await? as usize;
                assert!((2..=4_194_305).contains(&size), "a frame of {size} bytes");
                stream.read_u8().await?;
                let mut reply = vec![0; size - 1];
                stream.read_exact(&mut reply).await?;
                std::io::Result::Ok(reply)
            })
            .await
        });
        serde_json::from_slice(&reply.expect("an answer in time").unwrap()).unwrap()
    }

    fn call(&mut self, op: &str, args: Value) -> Value {
        self.exchange(&json!({"t": "req", "id": 1, "op": op, "args": args}))
    }

    fn mutate(&mut self, op: &str, args: Value) -> Value {
        let op_id = Uuid::now_v7();
        let done =
            self.exchange(&json!({"t": "req", "id": 1, "op": op, "args": args, "op_id": op_id}));
        assert_eq!(done["ok"], true, "{done}");
        done["result"].clone()
    }

    fn read(&mut self, folder: &str) -> Value {
        self.call("worktree.changes", json!({"worktree_id": folder}))
    }

    /// The error of a read that is refused or fails.
    fn failure(&mut self, folder: &str) -> Value {
        let answer = self.read(folder);
        assert_eq!(answer["ok"], false, "{answer}");
        answer["error"].clone()
    }
}

struct Core {
    base: PathBuf,
    home: PathBuf,
    repo: PathBuf,
    suffix: String,
    platform: Platform,
    child: Child,
    client: Client,
    project: String,
    /// The main folder of the project. It has no task.
    main: String,
    _scratch: TempDir,
}

impl Core {
    /// A project whose last commit has these files.
    fn start(files: &[(&str, &str)]) -> Option<Self> {
        let scratch = tempfile::tempdir().unwrap();
        let base = scratch.path().canonicalize().unwrap();
        let home = base.join("home");
        let repo = base.join("projects/demo");
        let suffix = Uuid::now_v7().simple().to_string()[16..].to_owned();
        let platform = native(&base, &suffix);
        for dir in ["home", "xdg", "config", "projects"] {
            let dir = base.join(dir);
            platform.paths.ensure_private_dir(&dir).unwrap();
        }
        let root = json!(base.join("projects"));
        write(
            &base.join("config/config.toml"),
            format!("config_version = 1\nprojects_root = {root}\n"),
        );
        write(
            &home.join(".gitconfig"),
            "[user]\nname = Agent\nemail = agent@example.invalid\n[gc]\nauto = 0\n\
             [maintenance]\nauto = false\n",
        );
        for name in [".bash_profile", ".profile", ".zprofile"] {
            write(&home.join(name), "export PATH=\"$HOME/.local/bin:$PATH\"\n");
        }
        write(
            &home.join(".config/fish/config.fish"),
            "fish_add_path --prepend $HOME/.local/bin\n",
        );
        fs::create_dir_all(home.join(".local/bin")).unwrap();
        let script = format!(
            "#!/bin/sh\n\
             home='{home}'\n\
             git='{git}'\n\
             at=\n\
             for word; do\n\
             \x20 case $word in diff | status | ls-files) at=$word; break ;; esac\n\
             done\n\
             \"$git\" \"$@\"\n\
             code=$?\n\
             if [ -n \"$at\" ] && [ -e \"$home/after-$at\" ]; then\n\
             \x20 unset GIT_INDEX_FILE\n\
             \x20 . \"$home/after-$at\" >&2\n\
             fi\n\
             exit $code\n",
            home = home.display(),
            git = real_git().display(),
        );
        fixture_fs::write_script(&home.join(".local/bin/git"), &script, 0o755).unwrap();

        fs::create_dir(&repo).unwrap();
        git(&home, &repo, &["init", "--initial-branch=main"]);
        for (path, text) in files {
            write(&repo.join(path), text);
        }
        git(&home, &repo, &["add", "--all", "--force"]);
        git(&home, &repo, &["commit", "--allow-empty", "-m", "files"]);

        let child = spawn(&base, &suffix);
        let client = Client::connect(&platform);
        let mut core = Self {
            base,
            home,
            repo,
            suffix,
            platform,
            child,
            client,
            project: String::new(),
            main: String::new(),
            _scratch: scratch,
        };
        core.ready();
        let path = json!({"path": core.repo});
        let project = core.client.mutate("project.register", path);
        core.project = text(&project["project"]["id"]);
        let listed = core
            .client
            .call("worktree.list", json!({"project_id": core.project}));
        core.main = text(&listed["result"]["worktrees"][0]["id"]);
        Some(core)
    }

    fn ready(&mut self) {
        let deadline = Instant::now() + BOUND;
        while self.client.call("core.status", json!({}))["result"]["core"]["state"] != "ready" {
            assert!(Instant::now() < deadline, "the core is not ready");
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// The core is killed, as by a power cut, and starts again after `meanwhile`.
    fn restart(&mut self, meanwhile: impl FnOnce(&Self)) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
        let _ = fs::remove_file(self.base.join("port.json"));
        meanwhile(self);
        self.child = spawn(&self.base, &self.suffix);
        self.client = Client::connect(&self.platform);
        self.ready();
    }

    /// Another connection of the owner.
    fn another(&self) -> Client {
        Client::connect(&native(&self.base, &self.suffix))
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.home, &self.repo, args)
    }

    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        write(&self.repo.join(path), text);
    }

    /// Git in the core runs this shell text right after the real command.
    fn after(&self, command: &str, text: &str) {
        write(&self.home.join(format!("after-{command}")), text);
    }

    fn changes(&mut self) -> Value {
        let answer = self.client.read(&self.main);
        assert_eq!(answer["ok"], true, "{answer}");
        answer["result"].clone()
    }

    #[track_caller]
    fn shows(&mut self, expected: &[&str]) -> Value {
        let changes = self.changes();
        assert_eq!(shown(&changes), expected);
        changes
    }

    fn copies(&self) -> PathBuf {
        self.platform.paths.dirs().runtime.join("changes")
    }

    #[track_caller]
    fn no_copy_is_left(&self) {
        let left: Vec<_> = fs::read_dir(self.copies()).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.platform.lifetime.stop(Duration::from_secs(8));
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn native(base: &Path, suffix: &str) -> Platform {
    ade_platform::native(PlatformConfig {
        root_override: Some(base.to_owned()),
        instance_suffix: Some(suffix.to_owned()),
        ..PlatformConfig::default()
    })
    .unwrap()
}

fn spawn(base: &Path, suffix: &str) -> Child {
    let log = File::options()
        .create(true)
        .append(true)
        .open(base.join("core.log"))
        .unwrap();
    Command::new(env!("CARGO_BIN_EXE_ade-core"))
        .args(["--service", "--test-loopback"])
        .arg(base.join("port.json"))
        .args(["--test-origin", "http://127.0.0.1", "--test-root"])
        .arg(base)
        .args(["--test-instance", suffix])
        .env("HOME", base.join("home"))
        .env("XDG_CONFIG_HOME", base.join("home/.config"))
        .env("XDG_RUNTIME_DIR", base.join("xdg"))
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap()
}

fn real_git() -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .expect("Git on the CI runner's PATH")
}

/// Git as the agent runs it.
fn git(home: &Path, dir: &Path, args: &[&str]) -> String {
    let output = Command::new(real_git())
        .args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    // A merge with a conflict ends with 1.
    assert!(
        output.status.success() || args[0] == "merge",
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn write(path: &Path, text: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn touch(path: &Path, at: SystemTime) {
    let file = File::options().append(true).open(path).unwrap();
    file.set_modified(at).unwrap();
}

fn text(value: &Value) -> String {
    value.as_str().expect("a string").to_owned()
}

/// One text for each file: its status and names, what is said about it, and its lines.
fn shown(changes: &Value) -> Vec<String> {
    let files = changes["files"].as_array().unwrap();
    let one = |file: &Value| {
        let names = match (file["old_path"].as_str(), file["new_path"].as_str()) {
            (Some(old), Some(new)) if old != new => format!("{old} -> {new}"),
            (old, new) => new.or(old).unwrap_or("?").to_owned(),
        };
        let mut row = format!("{} {names}", text(&file["status"]));
        for mark in ["binary", "truncated"] {
            if file[mark] == true {
                row = format!("{row}, {mark}");
            }
        }
        if let Some(reason) = file["omitted"].as_str() {
            row = format!("{row}, {reason}");
        }
        if !file["count"].is_null() {
            row = format!("{row} of {}", file["count"]);
        }
        for line in file["lines"].as_array().unwrap() {
            let mark = match line["kind"].as_str().unwrap() {
                "add" => "+",
                "delete" => "-",
                "context" => " ",
                _ => "",
            };
            row = format!("{row}\n{mark}{}", line["text"].as_str().unwrap());
        }
        row
    };
    files.iter().map(one).collect()
}

/// Every entry below a folder, with what a write to it would change.
fn entries(dir: &Path) -> Vec<(PathBuf, SystemTime, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten() {
        let path = entry.unwrap().path();
        // The core that runs takes files of its own away.
        let Ok(kind) = fs::symlink_metadata(&path) else {
            continue;
        };
        if kind.is_dir() {
            found.extend(entries(&path));
        }
        let content = if kind.is_file() {
            fs::read(&path).unwrap_or_default()
        } else {
            Vec::new()
        };
        found.push((path, kind.modified().unwrap(), content));
    }
    found.sort();
    found
}

/// The paths that are not the same in both. The content of a repository would flood the log.
fn changed<T: PartialEq>(before: &[T], after: &[T], path: fn(&T) -> &Path) -> Vec<PathBuf> {
    let gone = before.iter().filter(|entry| !after.contains(entry));
    let new = after.iter().filter(|entry| !before.contains(entry));
    gone.chain(new)
        .map(|entry| path(entry).to_owned())
        .collect()
}

#[test]
fn the_files_git_knows_are_compared_with_the_last_commit() {
    let one = "one\n";
    let files = [
        ("binary.bin", "\0one\n"),
        ("both.txt", one),
        ("deleted.txt", one),
        ("link.txt", one),
        ("moved.txt", "a moved file\n"),
        ("plain.txt", "a plain file\n"),
        ("run.txt", one),
        ("staged.txt", one),
        ("touched.bin", "\0one\n"),
        ("touched.txt", one),
        ("undone.txt", one),
        ("unstaged.txt", one),
    ];
    let Some(mut core) = Core::start(&files) else {
        return;
    };
    let nothing = core.shows(&[]);
    assert_eq!(nothing["total"], 0);

    core.write("unstaged.txt", "two\n");
    for name in ["both.txt", "staged.txt", "undone.txt"] {
        core.write(name, "two\n");
        core.git(&["add", name]);
    }
    core.write("both.txt", "three\n");
    core.write("undone.txt", one);
    let hour_ago = SystemTime::now() - Duration::from_secs(3600);
    touch(&core.repo.join("touched.txt"), hour_ago);
    touch(&core.repo.join("touched.bin"), hour_ago);
    core.write("binary.bin", "\0two\n");
    fs::remove_file(core.repo.join("deleted.txt")).unwrap();
    core.git(&["mv", "moved.txt", "renamed.txt"]);
    fs::rename(core.repo.join("plain.txt"), core.repo.join("elsewhere.txt")).unwrap();
    let link = core.repo.join("link.txt");
    fs::remove_file(&link).unwrap();
    fixture_fs::link_file(Path::new("staged.txt"), &link).unwrap();
    let script = core.repo.join("run.txt");
    let made = Command::new("chmod").arg("+x").arg(script).status();
    assert!(made.unwrap().success());

    let before = SystemTime::now();
    let changes = core.shows(&[
        "modified binary.bin, binary",
        "modified both.txt\n@@ -1 +1 @@\n-one\n+three",
        "deleted deleted.txt\n@@ -1 +0,0 @@\n-one",
        "modified link.txt\nmode 100644 -> 120000\n@@ -1 +0,0 @@\n-one\n@@ -0,0 +1 @@\n\
         +staged.txt\n\\ No newline at end of file",
        "deleted plain.txt\n@@ -1 +0,0 @@\n-a plain file",
        "renamed moved.txt -> renamed.txt",
        "modified run.txt\nmode 100644 -> 100755",
        "modified staged.txt\n@@ -1 +1 @@\n-one\n+two",
        "modified unstaged.txt\n@@ -1 +1 @@\n-one\n+two",
        "added elsewhere.txt\n@@ -0,0 +1 @@\n+a plain file",
    ]);
    assert_eq!(changes["worktree_id"], core.main.as_str());
    assert_eq!(changes["project_id"], core.project.as_str());
    assert_eq!(changes["branch"], "main");
    assert_eq!(changes["head"], core.git(&["rev-parse", "HEAD"]).trim());
    assert_eq!(changes["merging"], false);
    assert_eq!(changes["total"], 10);
    assert_eq!(changes["truncated"], false);
    let read_at = chrono::DateTime::parse_from_rfc3339(changes["read_at"].as_str().unwrap());
    let read_at = SystemTime::from(read_at.unwrap());
    let millisecond = Duration::from_millis(1);
    assert!(read_at + millisecond >= before && read_at <= SystemTime::now());
}

#[test]
fn a_merge_a_detached_commit_and_a_branch_without_one_are_told() {
    let Some(mut core) = Core::start(&[("a.txt", "base\n")]) else {
        return;
    };
    core.git(&["switch", "-c", "other"]);
    core.write("a.txt", "other\n");
    core.write("b.txt", "from other\n");
    core.git(&["add", "--all"]);
    core.git(&["commit", "-m", "other"]);
    core.git(&["switch", "main"]);
    core.write("a.txt", "main\n");
    core.git(&["commit", "--all", "-m", "main"]);
    core.git(&["merge", "other"]);
    let changes = core.shows(&[
        "modified a.txt\n@@ -1 +1,5 @@\n+<<<<<<< HEAD\n main\n+=======\n+other\n+>>>>>>> other",
        "added b.txt\n@@ -0,0 +1 @@\n+from other",
    ]);
    assert_eq!(changes["merging"], true);

    core.git(&["merge", "--abort"]);
    core.git(&["switch", "--detach"]);
    let changes = core.shows(&[]);
    assert_eq!(changes["merging"], false);
    assert_eq!(changes["branch"], Value::Null);
    assert_eq!(changes["head"], core.git(&["rev-parse", "HEAD"]).trim());

    core.git(&["switch", "--orphan", "fresh"]);
    core.write("staged.txt", "staged\n");
    core.git(&["add", "staged.txt"]);
    core.write("new.txt", "new\n");
    let changes = core.shows(&[
        "added staged.txt\n@@ -0,0 +1 @@\n+staged",
        "added new.txt\n@@ -0,0 +1 @@\n+new",
    ]);
    assert_eq!(changes["branch"], "fresh");
    assert_eq!(changes["head"], Value::Null);
    assert_eq!(changes["total"], 2);
}

#[test]
fn a_new_file_looks_as_it_does_once_it_is_staged() {
    let Some(mut core) = Core::start(&[(".gitignore", "*.log\n")]) else {
        return;
    };
    core.write("empty.txt", "");
    core.write("folder/inner.txt", "inner\n");
    core.write("image.bin", "a\0b\n");
    core.write("latin.txt", b"first\ncaf\xe9\n");
    core.write("open.txt", "one");
    core.write("text.txt", "one\ntwo\n");
    core.write("two\nlines.txt", "one\n");
    core.write("ignored.log", "log\n");
    core.write(".adehq/notes.md", "notes\n");
    let expected = [
        "added empty.txt",
        "added folder/inner.txt\n@@ -0,0 +1 @@\n+inner",
        "added image.bin, binary",
        "added latin.txt, truncated\n@@ -0,0 +1,2 @@\n+first",
        "added open.txt\n@@ -0,0 +1 @@\n+one\n\\ No newline at end of file",
        "added text.txt\n@@ -0,0 +1,2 @@\n+one\n+two",
        "added two\nlines.txt\n@@ -0,0 +1 @@\n+one",
    ];
    let changes = core.shows(&expected);
    assert_eq!(changes["total"], 7);
    assert_eq!(changes["truncated"], true);
    core.git(&["add", "--all"]);
    let changes = core.shows(&expected);
    assert_eq!(changes["total"], 7);
}

#[test]
fn a_long_file_leaves_room_for_the_others() {
    let long = |mark: &str| {
        let lines = (0..5000).map(|line| format!("{mark} {line}\n"));
        lines.collect::<String>()
    };
    let files = [
        ("package-lock.json", &*long("old")),
        ("src/main.ts", "one\n"),
    ];
    let Some(mut core) = Core::start(&files) else {
        return;
    };
    core.write("package-lock.json", long("new"));
    core.write("src/main.ts", "two\n");
    core.write("lines.txt", long("line"));
    core.write("wide.txt", format!("{}\n", "w".repeat(99)).repeat(2000));
    core.write("wider.txt", "w".repeat(100_000));
    core.write("zero.bin", vec![0; 200_000]);
    let changes = core.changes();
    let rows = shown(&changes);
    let first: Vec<_> = rows
        .iter()
        .map(|row| {
            let mut lines = row.lines();
            (lines.next().unwrap(), lines.count())
        })
        .collect();
    assert_eq!(
        first,
        [
            ("modified package-lock.json, truncated", 2048),
            ("modified src/main.ts", 3),
            ("added lines.txt, truncated", 2048),
            // Of 96 KiB the whole lines.
            ("added wide.txt, truncated", 984),
            ("added wider.txt, truncated", 0),
            ("added zero.bin, binary", 0),
        ]
    );
    assert_eq!(rows[1], "modified src/main.ts\n@@ -1 +1 @@\n-one\n+two");
    assert_eq!(changes["total"], 6);
    assert_eq!(changes["truncated"], true);
}

const KEY_NAMES: [&str; 18] = [
    ".env",
    ".env.local",
    "id_rsa",
    "id_ed25519.pub",
    "id_ecdsa",
    "credentials.json",
    "secrets.yaml",
    "server.pem",
    "server.key",
    "server.p12",
    "server.pfx",
    "server.jks",
    "server.keystore",
    ".ENV.PROD",
    "Id_Rsa.old",
    "SERVER.PEM",
    "secrets/readme.txt",
    "Credentials.d/deep/readme.txt",
];

fn key_names() -> [&'static str; KEY_NAMES.len()] {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("server.pem"), "").unwrap();
    let mut names = KEY_NAMES;
    if dir.path().join("SERVER.PEM").try_exists().unwrap() {
        let uppercase = names
            .iter_mut()
            .find(|name| **name == "SERVER.PEM")
            .unwrap();
        *uppercase = "OTHER-SERVER.PEM";
    }
    names
}

/// Files under the core's folders that hold the secret text: the log, the store, the runtime folder.
fn leaks(core: &Core) -> Vec<PathBuf> {
    let mut found = entries(&core.base);
    found.retain(|(path, _, content)| {
        !path.starts_with(&core.repo)
            && content
                .windows(SECRET.len())
                .any(|part| part == SECRET.as_bytes())
    });
    found.into_iter().map(|(path, ..)| path).collect()
}

#[test]
fn the_content_of_a_file_with_a_key_name_stays_in_the_core() {
    let key_names = key_names();
    let mut known: Vec<_> = ["changed", "gone", "away"]
        .iter()
        .flat_map(|kind| key_names.iter().map(move |name| format!("{kind}/{name}")))
        .collect();
    known.extend((0..key_names.len()).map(|at| format!("come/plain-{at}.txt")));
    let texts: Vec<_> = known
        .iter()
        .map(|path| format!("{SECRET} {path}\n"))
        .collect();
    let mut files: Vec<_> = known
        .iter()
        .map(String::as_str)
        .zip(texts.iter().map(String::as_str))
        .collect();
    files.push(("changed/.env.example", "NAME=\n"));
    let Some(mut core) = Core::start(&files) else {
        return;
    };
    for (at, name) in key_names.iter().enumerate() {
        core.write(&format!("changed/{name}"), format!("{SECRET} now\n"));
        fs::remove_file(core.repo.join("gone").join(name)).unwrap();
        // Out of a key's name and into one.
        let plain = format!("away/plain-{at}.txt");
        core.git(&["mv", &format!("away/{name}"), &plain]);
        let key = format!("come/{name}");
        fs::create_dir_all(core.repo.join(&key).parent().unwrap()).unwrap();
        core.git(&["mv", &format!("come/plain-{at}.txt"), &key]);
        core.write(&format!("new/{name}"), format!("{SECRET} new\n"));
    }
    core.write("changed/.env.example", "NAME=value\n");
    core.write("new/.env.example", "NAME=value\n");

    let answer = core.client.read(&core.main);
    assert!(!answer.to_string().contains(SECRET), "{answer}");
    let changes = &answer["result"];
    let mut rows = shown(changes);
    let examples = [
        "modified changed/.env.example\n@@ -1 +1 @@\n-NAME=\n+NAME=value",
        "added new/.env.example\n@@ -0,0 +1 @@\n+NAME=value",
    ];
    for example in examples {
        let at = rows.iter().position(|row| row == example);
        rows.remove(at.unwrap_or_else(|| panic!("{example} in {rows:?}")));
    }
    let mut expected: Vec<_> = key_names
        .iter()
        .enumerate()
        .flat_map(|(at, name)| {
            [
                format!("modified changed/{name}, key_name"),
                format!("deleted gone/{name}, key_name"),
                format!("renamed away/{name} -> away/plain-{at}.txt, key_name"),
                format!("renamed come/plain-{at}.txt -> come/{name}, key_name"),
                format!("added new/{name}, key_name"),
            ]
        })
        .collect();
    rows.sort();
    expected.sort();
    assert_eq!(rows, expected);
    assert_eq!(changes["total"], expected.len() + 2);
    assert_eq!(changes["truncated"], false);
    assert_eq!(leaks(&core), [] as [PathBuf; 0]);
}

/// The owner's own filter prints the file that Git gave it.
#[test]
fn a_filter_that_fails_does_not_tell_what_it_read() {
    let Some(mut core) = Core::start(&[(".env", "NAME=\n")]) else {
        return;
    };
    core.write(".env", SECRET);
    core.git(&["config", "filter.leaky.clean", "cat >&2; exit 1"]);
    core.git(&["config", "filter.leaky.required", "true"]);
    core.write(".git/info/attributes", ".env filter=leaky\n");
    let failure = core.client.failure(&core.main);
    assert_eq!(failure["code"], "git_failed", "{failure}");
    assert!(!failure.to_string().contains(SECRET), "{failure}");
    assert_eq!(leaks(&core), [] as [PathBuf; 0]);
    core.no_copy_is_left();
}

#[test]
fn links_are_not_followed_and_a_mass_of_files_is_one_row() {
    let Some(mut core) = Core::start(&[]) else {
        return;
    };
    let outside = core.base.join("outside");
    write(&outside.join("file.txt"), SECRET);
    let file = outside.join("file.txt");
    fixture_fs::link_file(&file, &core.repo.join("a-file")).unwrap();
    fixture_fs::link_directory(&outside, &core.repo.join("a-folder")).unwrap();
    let library = core.repo.join("library");
    write(&library.join("read.me"), "not the agent's\n");
    git(&core.home, &library, &["init"]);
    git(&core.home, &library, &["add", "--all"]);
    git(&core.home, &library, &["commit", "-m", "library"]);
    for file in 0..64 {
        core.write(&format!("few/{file:02}.txt"), "few\n");
        core.write(&format!("many/deep/{file:02}.txt"), "many\n");
    }
    core.write("many/last.txt", "many\n");
    core.write("own.txt", "own\n");

    let answer = core.client.read(&core.main);
    assert!(!answer.to_string().contains(SECRET), "{answer}");
    let changes = &answer["result"];
    let link = |name: &str, target: &Path| {
        format!(
            "added {name}\nmode 000000 -> 120000\n@@ -0,0 +1 @@\n+{}\n\\ No newline at end of file",
            target.display()
        )
    };
    let mut expected = vec![link("a-file", &file), link("a-folder", &outside)];
    expected.extend((0..64).map(|file| format!("added few/{file:02}.txt\n@@ -0,0 +1 @@\n+few")));
    expected.push("added library/, repository".into());
    expected.push("added many/, folder of 65".into());
    expected.push("added own.txt\n@@ -0,0 +1 @@\n+own".into());
    assert_eq!(shown(changes), expected);
    assert_eq!(changes["total"], 2 + 64 + 1 + 65 + 1);
    assert_eq!(changes["truncated"], false);
}

#[test]
fn new_files_do_not_push_out_what_changed() {
    let names: Vec<_> = (0..129).map(|file| format!("{file:03}.txt")).collect();
    let files: Vec<_> = names.iter().map(|name| (&**name, "one\n")).collect();
    let Some(mut core) = Core::start(&files) else {
        return;
    };
    core.write("000-new.txt", "new\n");
    for name in &names[..127] {
        core.write(name, "two\n");
    }
    core.write("001-new.txt", "new\n");
    let changes = core.changes();
    let rows = shown(&changes);
    assert_eq!(rows.len(), 128);
    assert_eq!(rows[126], "modified 126.txt\n@@ -1 +1 @@\n-one\n+two");
    assert_eq!(rows[127], "added 000-new.txt\n@@ -0,0 +1 @@\n+new");
    assert_eq!(changes["total"], 129);
    assert_eq!(changes["truncated"], true);

    for name in &names[127..] {
        core.write(name, "two\n");
    }
    let changes = core.changes();
    let rows = shown(&changes);
    assert_eq!(rows.len(), 128);
    assert_eq!(rows[127], "modified 127.txt\n@@ -1 +1 @@\n-one\n+two");
    assert_eq!(changes["total"], 131);
    assert_eq!(changes["truncated"], true);
}

#[test]
fn more_new_names_than_the_core_reads_do_not_hide_the_agents_own_file() {
    let Some(mut core) = Core::start(&[]) else {
        return;
    };
    let folder = core.repo.join("node_modules");
    fs::create_dir(&folder).unwrap();
    for file in 0..20_000 {
        File::create(folder.join(format!("{file:05}-{}", "n".repeat(220)))).unwrap();
    }
    core.write("own.txt", "own\n");
    let own = "added own.txt\n@@ -0,0 +1 @@\n+own";
    let changes = core.shows(&["added node_modules/, folder", own]);
    assert_eq!(changes["total"], Value::Null);
    assert_eq!(changes["truncated"], true);

    // Git knows the folder now, so each of its files stands for itself.
    core.write("node_modules/known", "known\n");
    core.git(&["add", "node_modules/known"]);
    let changes = core.changes();
    let rows = shown(&changes);
    assert_eq!(rows.len(), 128);
    assert_eq!(rows[0], "added node_modules/known\n@@ -0,0 +1 @@\n+known");
    assert!(rows[1].starts_with("added node_modules/00000-n"));
    assert_eq!(changes["total"], Value::Null);
    assert_eq!(changes["truncated"], true);
}

#[test]
fn a_small_new_folder_at_the_cut_does_not_keep_the_large_one_before_it_in_the_list() {
    let Some(mut core) = Core::start(&[]) else {
        return;
    };
    // Every name takes 240 bytes of the list. The large folder ends 6,304 bytes before the 4 MiB
    // that the core reads, and the small one needs 14,400.
    for (folder, files) in [("node_modules", 17_450), ("notes", 60)] {
        let path = core.repo.join(folder);
        fs::create_dir(&path).unwrap();
        for file in 0..files {
            let name = format!("{file:05}-{}", "n".repeat(232 - folder.len()));
            File::create(path.join(name)).unwrap();
        }
    }
    core.write("own.txt", "own\n");
    let changes = core.changes();
    let rows = shown(&changes);
    assert_eq!(rows[0], "added node_modules/, folder");
    let notes = rows.iter().filter(|row| row.starts_with("added notes/"));
    assert_eq!(notes.count(), 60);
    assert_eq!(rows[61..], ["added own.txt\n@@ -0,0 +1 @@\n+own"]);
    assert_eq!(changes["total"], Value::Null);
    assert_eq!(changes["truncated"], true);
}

#[test]
fn reading_changes_nothing_in_the_folder_and_in_git() {
    let files = [("changed.txt", "one\n"), ("touched.txt", "one\n")];
    let Some(mut core) = Core::start(&files) else {
        return;
    };
    core.write("changed.txt", "two\n");
    core.write("new.txt", "new\n");
    let hour_ago = SystemTime::now() - Duration::from_secs(3600);
    touch(&core.repo.join("touched.txt"), hour_ago);
    let expected = [
        "modified changed.txt\n@@ -1 +1 @@\n-one\n+two",
        "added new.txt\n@@ -0,0 +1 @@\n+new",
    ];
    let before = entries(&core.repo);
    core.shows(&expected);
    let after = entries(&core.repo);
    let touched = changed(&before, &after, |(path, ..)| path);
    assert_eq!(touched, [] as [PathBuf; 0]);
    core.no_copy_is_left();

    // The agent's own Git is at work.
    core.write(".git/index.lock", "");
    let before = entries(&core.repo);
    core.shows(&expected);
    let after = entries(&core.repo);
    let touched = changed(&before, &after, |(path, ..)| path);
    assert_eq!(touched, [] as [PathBuf; 0]);
}

/// The owner keeps the index in two files, and Git writes the big one anew when it has to.
#[test]
fn reading_writes_no_shared_index_into_the_repository() {
    let Some(mut core) = Core::start(&[("a.txt", "one\n"), ("b.txt", "one\n")]) else {
        return;
    };
    core.write("a.txt", "two\n");
    core.git(&["config", "core.splitIndex", "true"]);
    core.git(&["config", "splitIndex.maxPercentChange", "0"]);
    core.git(&["update-index", "--split-index"]);
    let names = |core: &Core| {
        let found = entries(&core.repo).into_iter();
        found
            .map(|(path, _, content)| (path, content))
            .collect::<Vec<_>>()
    };
    let hour_ago = SystemTime::now() - Duration::from_secs(3600);
    touch(&core.repo.join("b.txt"), hour_ago);
    let before = names(&core);
    core.shows(&["modified a.txt\n@@ -1 +1 @@\n-one\n+two"]);
    let touched = changed(&before, &names(&core), |(path, _)| path);
    assert_eq!(touched, [] as [PathBuf; 0]);
}

#[test]
fn the_copy_of_a_core_that_was_cut_off_goes_at_the_next_start() {
    let Some(mut core) = Core::start(&[("a.txt", "one\n")]) else {
        return;
    };
    core.shows(&[]);
    let left = core.copies().join("left");
    core.restart(|_| write(&left.join("index"), "left"));
    assert!(!left.exists());
    core.shows(&[]);
}

/// Git calls a file unchanged by its time and size, but not a file as new as the index itself.
#[test]
fn an_edit_in_the_second_of_the_commit_is_shown() {
    let Some(mut core) = Core::start(&[("a.txt", "one\n")]) else {
        return;
    };
    core.git(&["config", "core.trustctime", "false"]);
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let then = SystemTime::UNIX_EPOCH + Duration::from_secs(now.unwrap().as_secs() - 100);
    let file = core.repo.join("a.txt");
    core.write("a.txt", "two\n");
    touch(&file, then);
    core.git(&["commit", "--all", "-m", "two"]);
    core.write("a.txt", "six\n");
    touch(&file, then);
    touch(&core.repo.join(".git/index"), then);
    core.shows(&["modified a.txt\n@@ -1 +1 @@\n-two\n+six"]);
}

#[test]
fn a_file_that_cannot_be_opened_does_not_hide_the_others() {
    let files = [
        ("closed.txt", "one\n"),
        ("open.txt", "one\n"),
        (".env", "one\n"),
    ];
    let Some(mut core) = Core::start(&files) else {
        return;
    };
    for name in [
        "closed.txt",
        "open.txt",
        ".env",
        "new-closed.txt",
        "new.txt",
    ] {
        core.write(name, "two\n");
    }
    for name in ["closed.txt", ".env", "new-closed.txt"] {
        let path = core.repo.join(name);
        assert!(fixture_fs::deny_reading(&path).unwrap());
        assert!(File::open(&path).is_err(), "the test runs as root");
    }
    let changes = core.shows(&[
        "modified open.txt\n@@ -1 +1 @@\n-one\n+two",
        "modified .env, key_name",
        "modified closed.txt, unreadable",
        "added new-closed.txt, unreadable",
        "added new.txt\n@@ -0,0 +1 @@\n+two",
    ]);
    assert_eq!(changes["total"], 5);
    core.no_copy_is_left();
}

#[test]
fn a_slow_git_ends_the_read_and_the_others_do_not_wait_for_it() {
    let Some(mut core) = Core::start(&[("a.txt", "one\n")]) else {
        return;
    };
    core.write("a.txt", "two\n");
    let began = core.home.join("began");
    core.after("diff", &format!("touch '{}'\nsleep 60\n", began.display()));
    let clients: Vec<_> = (0..4).map(|_| core.another()).collect();
    let main = core.main.clone();
    let slow = thread::scope(|scope| {
        let slow = scope.spawn(|| {
            let start = Instant::now();
            (core.client.failure(&main), start.elapsed())
        });
        let deadline = Instant::now() + BOUND;
        while !began.exists() {
            assert!(Instant::now() < deadline, "Git did not start");
            thread::sleep(Duration::from_millis(20));
        }
        // Four reads run or wait at once.
        let main = &main;
        let waiting: Vec<_> = clients
            .into_iter()
            .map(|mut client| {
                scope.spawn(move || {
                    let start = Instant::now();
                    (client.failure(main), start.elapsed())
                })
            })
            .collect();
        let mut refused = 0;
        for answer in waiting {
            let (failure, waited) = answer.join().unwrap();
            if failure["code"] == "too_many_requests" {
                refused += 1;
                continue;
            }
            assert_eq!(failure["code"], "timeout", "{failure}");
            let details = json!({"what": "repo_queue", "after_ms": 5000});
            assert_eq!(failure["details"], details);
            assert!(waited >= Duration::from_secs(5), "{waited:?}");
            assert!(waited < Duration::from_secs(9), "{waited:?}");
        }
        assert_eq!(refused, 1);
        slow.join().unwrap()
    });
    let (failure, took) = slow;
    assert_eq!(failure["code"], "timeout", "{failure}");
    let details = json!({"what": "git", "after_ms": 10_000});
    assert_eq!(failure["details"], details);
    assert!(took >= Duration::from_secs(10), "{took:?}");
    assert!(took < Duration::from_secs(20), "{took:?}");
    core.no_copy_is_left();

    fs::remove_file(core.home.join("after-diff")).unwrap();
    let start = Instant::now();
    core.shows(&["modified a.txt\n@@ -1 +1 @@\n-one\n+two"]);
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_new_file_that_is_gone_before_its_turn_is_left_out() {
    let Some(mut core) = Core::start(&[("a.txt", "one\n")]) else {
        return;
    };
    core.write("a.txt", "two\n");
    core.write("gone.txt", "gone\n");
    core.write("new.txt", "new\n");
    core.after("ls-files", "rm -f gone.txt\n");
    let changes = core.shows(&[
        "modified a.txt\n@@ -1 +1 @@\n-one\n+two",
        "added new.txt\n@@ -0,0 +1 @@\n+new",
    ]);
    assert_eq!(changes["total"], 2);
}

#[test]
fn a_commit_or_another_branch_during_the_read_is_told() {
    let Some(mut core) = Core::start(&[("a.txt", "one\n")]) else {
        return;
    };
    core.write("a.txt", "two\n");
    core.write("new.txt", "new\n");
    for step in ["\"$git\" switch -q -c next", "\"$git\" commit -q -a -m two"] {
        core.after("diff", &format!("rm \"$home/after-diff\"\n{step}\n"));
        let failure = core.client.failure(&core.main);
        assert_eq!(failure["code"], "conflict", "{step}: {failure}");
        assert_eq!(failure["details"], json!({"reason": "changed"}), "{step}");
        core.no_copy_is_left();
    }
    let changes = core.shows(&["added new.txt\n@@ -0,0 +1 @@\n+new"]);
    assert_eq!(changes["branch"], "next");
}

#[test]
fn a_task_folder_is_read_and_its_end_during_the_read_is_told() {
    let Some(mut core) = Core::start(&[("a.txt", "one\n")]) else {
        return;
    };
    let made = core.client.mutate(
        "worktree.create",
        json!({
            "project_id": core.project, "task": "fix-login",
            "branch": {"name": "fix-login", "mode": "new"}, "base": {"ref": "main"}
        }),
    );
    let folder = PathBuf::from(text(&made["worktree"]["path"]));
    let id = text(&made["worktree"]["id"]);
    write(&folder.join("a.txt"), "two\n");
    let answer = core.client.read(&id);
    let expected = ["modified a.txt\n@@ -1 +1 @@\n-one\n+two"];
    assert_eq!(shown(&answer["result"]), expected);
    assert_eq!(answer["result"]["branch"], "fix-login");
    core.after("diff", &format!("rm -rf '{}'\n", folder.display()));
    let failure = core.client.failure(&id);
    assert_eq!(failure["code"], "conflict", "{failure}");
    assert_eq!(failure["details"], json!({"state": "missing"}));
    core.no_copy_is_left();
}

/// The commits that are not handed in yet (ADE-556, core-ipc.md 4.4.11). Where the comparison starts
/// is in `src/git/tests/changes/commits.rs`; here the main folder shows its last commit.
impl Core {
    fn start_with_commits(files: &[(&str, &str)]) -> Option<Self> {
        let mut core = Self::start(files)?;
        core.client = core.another_with_commits();
        Some(core)
    }

    fn another_with_commits(&self) -> Client {
        let platform = native(&self.base, &self.suffix);
        Client::with(&platform, &["worktree_changes", "worktree_commits"])
    }

    fn commit(&self) {
        self.git(&["add", "--all", "--force"]);
        self.git(&["commit", "-m", "work"]);
    }

    fn commits(&mut self) -> Value {
        let args = json!({"worktree_id": self.main});
        let answer = self.client.call("worktree.commits", args);
        assert_eq!(answer["ok"], true, "{answer}");
        answer["result"].clone()
    }
}

#[test]
fn the_last_commit_is_shown_as_git_has_it() {
    let one = "one\n";
    let files = [
        ("binary.bin", "\0one\n"),
        ("deleted.txt", one),
        ("moved.txt", "a moved file\n"),
        ("plain.txt", one),
        ("run.txt", one),
    ];
    let Some(mut core) = Core::start_with_commits(&files) else {
        return;
    };
    let base = core.git(&["rev-parse", "HEAD"]);
    core.write("binary.bin", "\0two\n");
    core.write("new/added.txt", "new\n");
    core.write("plain.txt", "two\n");
    fs::remove_file(core.repo.join("deleted.txt")).unwrap();
    core.git(&["mv", "moved.txt", "renamed.txt"]);
    let made = Command::new("chmod")
        .arg("+x")
        .arg(core.repo.join("run.txt"))
        .status();
    assert!(made.unwrap().success());
    core.commit();
    // Unsaved and new files are for the other answer.
    core.write("plain.txt", "three\n");
    core.write("unsaved.txt", one);

    let commits = core.commits();
    assert_eq!(
        shown(&commits),
        [
            "modified binary.bin, binary",
            "deleted deleted.txt\n@@ -1 +0,0 @@\n-one",
            "added new/added.txt\n@@ -0,0 +1 @@\n+new",
            "modified plain.txt\n@@ -1 +1 @@\n-one\n+two",
            "renamed moved.txt -> renamed.txt",
            "modified run.txt\nmode 100644 -> 100755",
        ]
    );
    assert_eq!(commits["worktree_id"], core.main.as_str());
    assert_eq!(commits["project_id"], core.project.as_str());
    assert_eq!(commits["branch"], "main");
    assert_eq!(commits["target"], "main");
    assert_eq!(commits["head"], core.git(&["rev-parse", "HEAD"]).trim());
    assert_eq!(commits["base"], base.trim());
    assert_eq!(commits["since"], "last_commit");
    assert_eq!(commits["includes_handed_in"], false);
    assert_eq!(commits["commits"], 1);
    assert_eq!(commits["total"], 6);
    assert_eq!(commits["truncated"], false);
    assert!(commits["read_at"].is_string(), "{commits}");
}

#[test]
fn the_content_of_a_committed_file_with_a_key_name_stays_in_the_core() {
    let key_names = key_names();
    let mut known: Vec<_> = ["away", "changed", "gone"]
        .iter()
        .flat_map(|kind| key_names.iter().map(move |name| format!("{kind}/{name}")))
        .collect();
    known.extend((0..key_names.len()).map(|at| format!("come/plain-{at}.txt")));
    let texts: Vec<_> = known
        .iter()
        .map(|path| format!("{SECRET} {path}\n"))
        .collect();
    let files: Vec<_> = known
        .iter()
        .map(String::as_str)
        .zip(texts.iter().map(String::as_str))
        .collect();
    let Some(mut core) = Core::start_with_commits(&files) else {
        return;
    };
    // Unlike the files that go, so Git does not take a new one for a renamed one.
    let new = format!("{SECRET}\n{}", "a line of a new file\n".repeat(20));
    for (at, name) in key_names.iter().enumerate() {
        core.write(&format!("changed/{name}"), format!("{SECRET} now\n"));
        fs::remove_file(core.repo.join("gone").join(name)).unwrap();
        // Out of a key's name and into one.
        core.git(&[
            "mv",
            &format!("away/{name}"),
            &format!("away/plain-{at}.txt"),
        ]);
        let key = format!("come/{name}");
        fs::create_dir_all(core.repo.join(&key).parent().unwrap()).unwrap();
        core.git(&["mv", &format!("come/plain-{at}.txt"), &key]);
        core.write(&format!("new/{name}"), &new);
    }
    core.write("new/open.txt", "open\n");
    core.commit();

    let commits = core.commits();
    assert!(!commits.to_string().contains(SECRET), "{commits}");
    let mut rows = shown(&commits);
    let mut expected: Vec<_> = key_names
        .iter()
        .enumerate()
        .flat_map(|(at, name)| {
            [
                format!("modified changed/{name}, key_name"),
                format!("deleted gone/{name}, key_name"),
                format!("renamed away/{name} -> away/plain-{at}.txt, key_name"),
                format!("renamed come/plain-{at}.txt -> come/{name}, key_name"),
                format!("added new/{name}, key_name"),
            ]
        })
        .collect();
    expected.push("added new/open.txt\n@@ -0,0 +1 @@\n+open".into());
    rows.sort();
    expected.sort();
    assert_eq!(rows, expected);
    assert_eq!(commits["total"], expected.len());
    assert_eq!(commits["truncated"], false);
    assert_eq!(leaks(&core), [] as [PathBuf; 0]);
}

#[test]
fn reading_the_commits_changes_nothing_in_the_folder_and_in_git() {
    let Some(mut core) = Core::start_with_commits(&[("a.txt", "one\n")]) else {
        return;
    };
    core.write("a.txt", "two\n");
    core.commit();
    core.write("a.txt", "three\n");
    core.write("new.txt", "new\n");
    let hour_ago = SystemTime::now() - Duration::from_secs(3600);
    touch(&core.repo.join("a.txt"), hour_ago);
    // The agent's own Git is at work the second time.
    for busy in [false, true] {
        if busy {
            core.write(".git/index.lock", "");
        }
        let before = entries(&core.repo);
        let commits = core.commits();
        assert_eq!(shown(&commits), ["modified a.txt\n@@ -1 +1 @@\n-one\n+two"]);
        let after = entries(&core.repo);
        let touched = changed(&before, &after, |(path, ..)| path);
        assert_eq!(touched, [] as [PathBuf; 0]);
        assert!(!core.copies().exists(), "the index was copied");
    }
}

#[test]
fn the_commits_wait_for_the_folder_and_count_among_the_four_reads() {
    let Some(mut core) = Core::start_with_commits(&[("a.txt", "one\n")]) else {
        return;
    };
    core.write("a.txt", "two\n");
    core.commit();
    let began = core.home.join("began");
    core.after("diff", &format!("touch '{}'\nsleep 60\n", began.display()));
    let clients: Vec<_> = (0..4).map(|_| core.another_with_commits()).collect();
    let main = core.main.clone();
    thread::scope(|scope| {
        let slow = scope.spawn(|| core.client.failure(&main));
        let deadline = Instant::now() + BOUND;
        while !began.exists() {
            assert!(Instant::now() < deadline, "Git did not start");
            thread::sleep(Duration::from_millis(20));
        }
        let args = json!({"worktree_id": main});
        let waiting: Vec<_> = clients
            .into_iter()
            .map(|mut client| {
                let args = args.clone();
                scope.spawn(move || client.call("worktree.commits", args)["error"].clone())
            })
            .collect();
        let mut refused = 0;
        for answer in waiting {
            let failure = answer.join().unwrap();
            if failure["code"] == "too_many_requests" {
                refused += 1;
                continue;
            }
            assert_eq!(failure["code"], "timeout", "{failure}");
            let details = json!({"what": "repo_queue", "after_ms": 5000});
            assert_eq!(failure["details"], details);
        }
        assert_eq!(refused, 1);
        assert_eq!(slow.join().unwrap()["code"], "timeout");
    });
    assert_eq!(
        shown(&core.commits()),
        ["modified a.txt\n@@ -1 +1 @@\n-one\n+two"]
    );
}

impl Core {
    /// A worktree row as a page that connects now reads it.
    fn row(&self, id: &str) -> Value {
        let args = json!({"topics": ["worktrees"], "snapshot": true});
        let read = self.another().call("events.subscribe", args);
        let rows = read["result"]["snapshot"]["worktrees"].as_array().unwrap();
        rows.iter().find(|row| row["id"] == id).unwrap().clone()
    }

    /// Waits until a page that connects now reads this value in the main folder's row and this
    /// state of the project. `events.subscribe` runs no Git, unlike `worktree.list`.
    #[track_caller]
    fn main_becomes(&self, field: &str, value: &Value, state: &str) {
        let deadline = Instant::now() + BOUND;
        loop {
            let args = json!({"topics": ["projects", "worktrees"], "snapshot": true});
            let read = self.another().call("events.subscribe", args);
            let snapshot = &read["result"]["snapshot"];
            let rows = snapshot["worktrees"].as_array().unwrap();
            let main = rows.iter().find(|row| row["id"] == self.main).unwrap();
            if main[field] == *value && snapshot["projects"][0]["state"] == state {
                return;
            }
            assert!(Instant::now() < deadline, "{read}");
            thread::sleep(Duration::from_millis(200));
        }
    }
}

/// ADE-851: the main folder's branch follows a switch made outside ADE, and so does the folder's
/// disappearance, without a `worktree.list` from anybody.
#[test]
fn the_main_folder_is_followed_without_a_listing() {
    let Some(core) = Core::start(&[("a.txt", "one\n")]) else {
        return;
    };
    core.git(&["switch", "-c", "feat/x"]);
    core.main_becomes("branch", &json!("feat/x"), "ok");
    core.git(&["switch", "--detach"]);
    core.main_becomes("branch", &Value::Null, "ok");
    // From one detached commit to another: only the commit in HEAD changes.
    core.git(&["commit", "--allow-empty", "-m", "on no branch"]);
    let head = core.git(&["rev-parse", "HEAD"]);
    core.main_becomes("head", &json!(head.trim()), "ok");

    let away = core.repo.with_file_name("away");
    fs::rename(&core.repo, &away).unwrap();
    core.main_becomes("branch", &Value::Null, "missing");
    fs::rename(&away, &core.repo).unwrap();
    core.git(&["switch", "main"]);
    core.main_becomes("branch", &json!("main"), "ok");
}

/// ADE-851: a repository whose turn another operation holds keeps no other project from being
/// followed.
#[test]
fn a_busy_repository_does_not_hold_up_the_other_projects() {
    let Some(mut core) = Core::start(&[("a.txt", "one\n")]) else {
        return;
    };
    // The look takes the projects in the order they were added: this one comes after.
    let other = core.repo.with_file_name("other");
    fs::create_dir(&other).unwrap();
    git(&core.home, &other, &["init", "--initial-branch=main"]);
    git(
        &core.home,
        &other,
        &["commit", "--allow-empty", "-m", "files"],
    );
    let added = core
        .client
        .mutate("project.register", json!({"path": other}));
    let listed = core.client.call(
        "worktree.list",
        json!({"project_id": added["project"]["id"]}),
    );
    let second = text(&listed["result"]["worktrees"][0]["id"]);

    // A listing with the folders' states holds the first repository's turn through `git status`.
    let held = core.home.join("held");
    let let_go = core.home.join("let-go");
    core.after(
        "status",
        &format!(
            "touch '{}'\nwhile [ ! -e '{}' ]; do sleep 0.1; done\n",
            held.display(),
            let_go.display()
        ),
    );
    let mut holder = core.another();
    let args = json!({"project_id": core.project, "status": true});
    thread::scope(|scope| {
        let holding = scope.spawn(move || holder.call("worktree.list", args));
        let deadline = Instant::now() + BOUND;
        while !held.exists() {
            assert!(Instant::now() < deadline, "Git did not start");
            thread::sleep(Duration::from_millis(20));
        }
        core.git(&["switch", "-c", "feat/x"]);
        git(&core.home, &other, &["switch", "-c", "fix/y"]);
        let deadline = Instant::now() + BOUND;
        while core.row(&second)["branch"] != "fix/y" {
            assert!(Instant::now() < deadline, "{}", core.row(&second));
            thread::sleep(Duration::from_millis(200));
        }
        // The first repository is still held, and its row waits for the turn.
        assert_eq!(core.row(&core.main)["branch"], "main");
        assert!(!holding.is_finished());
        write(&let_go, "");
        assert_eq!(holding.join().unwrap()["ok"], true);
    });
    core.main_becomes("branch", &json!("feat/x"), "ok");
}
