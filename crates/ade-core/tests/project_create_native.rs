use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use ade_core::supervisor::{Options, run};
use ade_platform::{
    BaseEnvironment, Environment, HostOs, IpcStream, Platform, PlatformConfig, PlatformError,
    ShellInfo, Shells, host_os,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::Runtime,
    time::timeout,
};
use uuid::Uuid;

#[path = "fixtures/project_clone_https.rs"]
mod project_clone_https;

const BOUND: Duration = Duration::from_secs(40);

struct FixtureEnvironment {
    native: Arc<dyn Shells>,
    env: Environment,
}

impl Shells for FixtureEnvironment {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.native.default_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        self.native.available()
    }

    fn base_environment(&self, _: bool) -> Result<BaseEnvironment, PlatformError> {
        Ok(BaseEnvironment {
            env: self.env.clone(),
            source: ade_platform::EnvSource::Inherited,
            warnings: Vec::new(),
        })
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        self.native.resolve_program(name, env)
    }
}

async fn exchange(stream: &mut dyn IpcStream, message: Value) -> Value {
    timeout(BOUND, async {
        let data = serde_json::to_vec(&message).unwrap();
        stream
            .write_u32(u32::try_from(data.len() + 1).unwrap())
            .await
            .unwrap();
        stream.write_u8(0).await.unwrap();
        stream.write_all(&data).await.unwrap();
        let length = stream.read_u32().await.unwrap() as usize;
        assert!((2..=4_194_305).contains(&length));
        assert_eq!(stream.read_u8().await.unwrap(), 0);
        let mut data = vec![0; length - 1];
        stream.read_exact(&mut data).await.unwrap();
        serde_json::from_slice(&data).unwrap()
    })
    .await
    .unwrap_or_else(|_| panic!("timed out reading {}", message["op"]))
}

struct ChildCore {
    child: Child,
    lifetime: Arc<dyn ade_platform::CoreLifetime>,
}

impl Drop for ChildCore {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

struct Core {
    process: ChildCore,
    runtime: Runtime,
    stream: Box<dyn IpcStream>,
}

impl Core {
    fn start(platform: &Platform, root: &Path, suffix: &str) -> Self {
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "run_creation_fixture_service",
                "--nocapture",
            ])
            .env("ADE_CREATION_FIXTURE_ROOT", root)
            .env("ADE_CREATION_FIXTURE_INSTANCE", suffix)
            .spawn()
            .unwrap();
        let process = ChildCore {
            child,
            lifetime: platform.lifetime.clone(),
        };
        let runtime = Runtime::new().unwrap();
        let mut stream = runtime
            .block_on(platform.ipc.connect(BOUND))
            .expect("native IPC")
            .stream;
        let welcome = runtime.block_on(exchange(stream.as_mut(), json!({
            "t":"hello", "protocol":{"versions":[1]}, "client":{"name":"creation-test","version":"1"},
            "features":["agents","accounts","create_project","worktrees"]
        })));
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        assert_eq!(
            process.lifetime.running().unwrap().unwrap().process.pid,
            process.child.id()
        );
        Self {
            process,
            runtime,
            stream,
        }
    }

    fn stop(mut self) {
        let stopped = self.process.lifetime.stop(BOUND).unwrap();
        assert_eq!(stopped, ade_platform::Stopped::Graceful);
        assert!(self.process.child.wait().unwrap().success());
    }

    fn call(&mut self, op: &str, args: Value, write: bool) -> Value {
        let mut frame = json!({"t":"req", "id":1, "op":op, "args":args});
        if write {
            frame["op_id"] = json!(Uuid::now_v7());
        }
        let reply = self.runtime.block_on(exchange(self.stream.as_mut(), frame));
        assert_eq!(reply["ok"], true, "{op}: {reply}");
        reply["result"].clone()
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("missing-config"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

#[test]
#[ignore = "run by the native creation test as the core process"]
fn run_creation_fixture_service() {
    let root = PathBuf::from(std::env::var_os("ADE_CREATION_FIXTURE_ROOT").unwrap());
    let suffix = std::env::var("ADE_CREATION_FIXTURE_INSTANCE").unwrap();
    let mut platform = fixture_platform(&root, &suffix);
    let home = platform.paths.canonicalize(platform.paths.home()).unwrap();
    let mut env = Environment::new();
    for key in ["PATH", "PATHEXT", "SystemRoot", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(key) {
            env.set(key, value);
        }
    }
    env.set("HOME", home.as_path().as_os_str());
    env.set("USERPROFILE", home.as_path().as_os_str());
    env.set("XDG_CONFIG_HOME", home.as_path().join(".config"));
    platform.shells = Arc::new(FixtureEnvironment {
        native: platform.shells,
        env,
    });

    run(platform, Options::default()).unwrap();
}

fn fixture_platform(root: &Path, suffix: &str) -> Platform {
    ade_platform::native(PlatformConfig {
        root_override: Some(root.to_owned()),
        instance_suffix: Some(suffix.to_owned()),
        ..PlatformConfig::default()
    })
    .unwrap()
}

#[test]
fn an_owner_creates_and_clones_under_a_native_unicode_path_and_adds_sibling_worktrees() {
    let temp = if host_os() == HostOs::Macos {
        tempfile::tempdir_in("/tmp").unwrap()
    } else {
        tempfile::tempdir().unwrap()
    };
    let root = temp.path().to_owned();
    let projects = root.join("OneDrive Fixture").join("Рабочая папка");
    fs::create_dir_all(&projects).unwrap();
    let suffix = Uuid::now_v7().simple().to_string()[20..].to_owned();
    let platform = fixture_platform(&root, &suffix);
    let home = platform.paths.home().to_owned();
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&platform.paths.dirs().config).unwrap();
    fs::write(
        platform.paths.dirs().config.join("config.toml"),
        format!("config_version = 1\nprojects_root = {}\n", json!(projects)),
    )
    .unwrap();

    let source = temp.path().join("remote");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "-q", "--initial-branch=source"]);
    fs::write(source.join("README.md"), "An existing project\n").unwrap();
    git(&source, &["add", "README.md"]);
    git(
        &source,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "Initial",
        ],
    );
    git(&source, &["update-server-info"]);
    let original = git(&source, &["rev-parse", "HEAD"]);
    let server = project_clone_https::HttpsGit::start(temp.path(), source.join(".git"));
    let gitconfig = format!(
        "[user]\nname = Owner\nemail = owner@example.invalid\n[commit]\ngpgsign = true\n[init]\ndefaultBranch = owner-default\n[core]\nautocrlf = false\n[http]\n{}sslCAInfo = {}\nproxy =\n",
        if host_os() == HostOs::Windows {
            "schannelUseSSLCAInfo = true\n"
        } else {
            ""
        },
        json!(server.cert),
    );
    fs::write(home.join(".gitconfig"), gitconfig).unwrap();
    let mut core = Core::start(&platform, &root, &suffix);
    let end = Instant::now() + BOUND;
    loop {
        let status = core.call("core.status", json!({}), false);
        if status["core"]["state"] == "ready" {
            assert_eq!(status["git"]["available"], true, "{status}");
            break;
        }
        assert!(
            Instant::now() < end,
            "the core did not become ready: {status}"
        );
        thread::sleep(Duration::from_millis(20));
    }
    eprintln!("native core reached ready");
    for (key, branch, code) in [
        ("fresh", "main", json!({"kind":"new"})),
        (
            "copied",
            "source",
            json!({"kind":"clone", "url":server.url("sample.git")}),
        ),
    ] {
        let args = json!({
            "name":"Native project", "key":key, "code":code, "agent_mode":"single",
            "roles":[{"key":"agent", "title":"Agent", "client":"claude_code", "start":"later"}]
        });
        let plan = core.call("project.plan", json!({"args":args}), false);
        assert_eq!(plan["plan"]["problems"], json!([]), "{plan}");
        let result = core.call(
            "project.create",
            json!({"args":args,"plan_hash":plan["plan_hash"]}),
            true,
        );
        eprintln!("native project request returned for {key}");
        assert_eq!(result["creation"]["state"], "done", "{result}");
        assert_eq!(result["project"]["default_branch"], branch, "{result}");
        let target = projects.join(key);
        assert_eq!(git(&target, &["rev-list", "--count", "HEAD"]), "1");
        let head = git(&target, &["rev-parse", "HEAD"]);
        if key == "fresh" {
            assert_eq!(
                git(&target, &["log", "-1", "--format=%an <%ae>"]),
                "Owner <owner@example.invalid>"
            );
            assert!(!git(&target, &["cat-file", "-p", "HEAD"]).contains("gpgsig"));
        } else {
            assert_eq!(head, original);
            assert_eq!(
                fs::read(target.join("README.md")).unwrap(),
                b"An existing project\n"
            );
        }
        let worktree = core.call(
            "worktree.create",
            json!({
                "project_id":result["project"]["id"], "task":"task",
                "branch":{"name":"task","mode":"new"}, "base":{"ref":branch}
            }),
            true,
        );
        let sibling = projects.join(".worktrees").join(key).join("task");
        assert!(sibling.join(".git").is_file(), "{worktree}");
        assert_eq!(git(&sibling, &["rev-parse", "HEAD"]), head);
        eprintln!("native worktree ready for {key}");
    }
    core.stop();
}
