//! Real platform and Git with disposable repositories and client fixtures.
#[test]
fn worktree_sandbox_refuses_on_other_platforms() {
    if ade_platform::host_os() == ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out(
            "this refusal case needs a host without the Linux worktree sandbox",
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = ade_platform::native(ade_platform::PlatformConfig {
        root_override: Some(root.path().into()),
        instance_suffix: Some("sandbox".into()),
        ..Default::default()
    })
    .unwrap();
    assert!(
        matches!(platform.sandbox.capability(),ade_platform::SandboxCapability::None{reason} if !reason.is_empty())
    );
    assert_eq!(
        platform
            .sandbox
            .preflight(platform.pty.as_ref())
            .unwrap_err()
            .code(),
        "unsupported"
    );
}

use ade_core::{Language, git, wire};
#[path = "../src/pty/lifecycle/worktree_sandbox.rs"]
mod sandbox;

mod linux {
    use super::{
        Language,
        sandbox::{self, Bindings, Checkout},
    };
    use ade_core::{
        git::{GitRunner, refresh_git},
        store::UnitKind,
        wire::agents::AccountClient,
    };
    use ade_platform::{
        Environment, ExitStatus, LaunchSpec, OutputEnd, Platform, PlatformConfig, PtyOutput,
        PtySize, Settled,
    };
    use serde_json::{Value, json};
    use std::{
        fs,
        io::{Read, Write},
        net::TcpListener,
        path::{Path, PathBuf},
        process::Command,
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };
    use uuid::Uuid;

    const WAIT: Duration = Duration::from_secs(20);
    const CORE: &str = env!("CARGO_BIN_EXE_ade-core");
    const BRANCH: &str = "team/assigned";

    struct Output;
    impl PtyOutput for Output {
        fn bytes(&self, _: &[u8]) {}
        fn settled(&self, _: Settled) {}
        fn closed(&self, _: OutputEnd) {}
    }

    /// Where the fixture's home and project are.
    #[derive(Clone, Copy, PartialEq)]
    enum Layout {
        Plain,
        /// The home is reached through a link above it, as on Fedora Atomic.
        Linked,
        /// As `Linked`, with the project and the launch's own folders outside the home.
        LinkedProjectOutside,
    }

    struct Fixture {
        _root: tempfile::TempDir,
        _owner: tempfile::TempDir,
        platform: Arc<Platform>,
        runner: GitRunner,
        home: PathBuf,
        /// The home as the system record and HOME spell it, when that leads through a link.
        recorded: Option<PathBuf>,
        main: PathBuf,
        common: PathBuf,
        work: PathBuf,
        admin: PathBuf,
        runtime: PathBuf,
        socket: PathBuf,
        listener: Option<Box<dyn ade_platform::IpcListener>>,
        _guard: ade_platform::InstanceGuard,
        generation: PathBuf,
        state: PathBuf,
    }

    fn git(cwd: &Path, args: &[&str]) -> String {
        let output = Command::new("/usr/bin/git")
            .current_dir(cwd)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "Git fixture failed at {args:?}");
        String::from_utf8(output.stdout).unwrap().trim().into()
    }

    fn executable(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        ade_platform::fixture_fs::write_script(path, text, 0o700).unwrap();
    }

    impl Fixture {
        fn new() -> Self {
            Self::build(Layout::Plain)
        }

        fn build(layout: Layout) -> Self {
            let root = tempfile::tempdir_in("/tmp").unwrap();
            let base = root.path();
            let owner = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
            let top = owner.path().canonicalize().unwrap();
            let (home, recorded) = if layout == Layout::Plain {
                (top.clone(), None)
            } else {
                let home = top.join("var/home/user");
                fs::create_dir_all(&home).unwrap();
                ade_platform::fixture_fs::link_directory(Path::new("var/home"), &top.join("home"))
                    .unwrap();
                (home, Some(top.join("home/user")))
            };
            let projects = if layout == Layout::LinkedProjectOutside {
                top.join("project")
            } else {
                home.join("project")
            };
            let main = projects.join("main");
            let work = projects.join("assigned");
            let common = main.join(".git");
            let admin = common.join("worktrees/assigned");
            let runtime = base.join("runtime");
            let socket = runtime.join("ade/core.sock");
            let (generation, state) = match (layout, &recorded) {
                (Layout::Linked, Some(written)) => (
                    written.join(".local/state/ade/generation"),
                    written.join(".local/state/ade/private"),
                ),
                (Layout::LinkedProjectOutside, _) => (top.join("generation"), top.join("private")),
                _ => (base.join("generation"), base.join("private")),
            };
            for dir in [
                &main,
                socket.parent().unwrap(),
                &generation,
                &home.join(".claude"),
            ] {
                fs::create_dir_all(dir).unwrap();
            }

            fs::write(runtime.join("unrelated"), "desktop").unwrap();
            fs::write(generation.join("settings"), "fixture").unwrap();
            fs::write(generation.join("control"), "fixture-only").unwrap();
            fs::write(home.join(".gitconfig"),"[user]\nname = Sandbox Fixture\nemail = fixture@example.invalid\n[core]\nhooksPath = ~/.hooks\n").unwrap();
            executable(
                &home.join(".hooks/pre-commit"),
                "#!/bin/sh\ntouch ran-hook\n",
            );
            executable(
                &home.join("tools/client"),
                "#!/bin/sh\nexec /bin/sh -ec \"$1\"\n",
            );
            ade_platform::fixture_fs::link_directory(Path::new("tools"), &home.join("bin"))
                .unwrap();
            git(&main, &["init", "-b", "main"]);
            fs::write(main.join("tracked"), "original").unwrap();
            git(&main, &["add", "tracked"]);
            git(&main, &["commit", "-m", "base"]);
            // Packing a branch removes its loose ref, but leaves its reflog.
            // Exercise Git's update with and without that existing protected file.
            git(&main, &["branch", "team/packed-logged"]);
            git(
                &main,
                &["-c", "core.logAllRefUpdates=false", "branch", "team/packed"],
            );
            git(&main, &["pack-refs", "--all"]);
            git(&main, &["worktree", "add", "-b", BRANCH, "../assigned"]);
            git(
                &main,
                &["worktree", "add", "-b", "team/sibling", "../sibling"],
            );
            fs::write(admin.join("config.worktree"), "").unwrap();
            let platform = Arc::new(
                ade_platform::native(PlatformConfig {
                    root_override: Some(base.join("ade")),
                    instance_suffix: Some("sandbox".into()),
                    ..Default::default()
                })
                .unwrap(),
            );
            let guard = platform.lifetime.acquire_instance().unwrap();
            let listener = platform.ipc.bind(&guard).unwrap();
            let ade_platform::EndpointAddress::UnixSocket(endpoint) =
                platform.ipc.address().unwrap()
            else {
                panic!("Linux socket")
            };
            // Expose the same listener at the standard XDG rendezvous inside the mount namespace.
            fs::hard_link(endpoint, &socket).unwrap();
            let runner = GitRunner::new(platform.clone(), Arc::new(Mutex::new(UnitKind::Unknown)));
            refresh_git(
                &runner,
                &main,
                Some("/usr/bin/git".into()),
                Environment::default(),
            )
            .unwrap();
            Self {
                _root: root,
                _owner: owner,
                platform,
                runner,
                home,
                recorded,
                main,
                common,
                work,
                admin,
                runtime,
                socket,
                listener: Some(listener),
                _guard: guard,
                generation,
                state,
            }
        }

        /// The home as HOME and the core spell it.
        fn written(&self) -> &Path {
            self.recorded.as_deref().unwrap_or(&self.home)
        }
        fn checkout(&self) -> Checkout<'_> {
            Checkout {
                project: &self.main,
                common: &self.common,
                admin: &self.admin,
                path: &self.work,
                branch: BRANCH,
            }
        }
        fn spec(&self, script: &str) -> LaunchSpec {
            let mut env = Environment::new();
            env.set("HOME", self.written());
            env.set("PATH", "/usr/bin:/bin");
            env.set("XDG_RUNTIME_DIR", &self.runtime);
            env.set("ADE_CLI", CORE);
            env.set("ADE_CONTROL_FILE", self.generation.join("control"));
            env.set("ADE_GENERATION", "1");
            env.set("ADE_TERMINAL_ID", Uuid::now_v7().to_string());
            env.set("ADE_ROLE_ID", Uuid::now_v7().to_string());
            env.set("SETTINGS", self.generation.join("settings"));
            env.set("COMMON", &self.common);
            env.set("ADMIN", &self.admin);
            LaunchSpec {
                program: self.written().join("bin/client"),
                args: vec![script.into()],
                env,
                cwd: self.work.clone(),
                tag: format!("{}:1", Uuid::now_v7()),
                sandbox: None,
            }
        }
        fn run(&self, script: &str) {
            self.client(
                AccountClient::ClaudeCode,
                self.spec(script),
                vec![self.home.join(".claude")],
            );
        }
        fn client(&self, client: AccountClient, mut spec: LaunchSpec, storage: Vec<PathBuf>) {
            let bindings = Bindings {
                client,
                owner: self.written(),
                storage: &storage,
                generation: &self.generation,
                state: &self.state,
                socket: &self.socket,
                executables: &[CORE.into()],
            };
            let checkout = self.checkout();
            let prepared = match &self.recorded {
                Some(recorded) => bindings.prepare_recorded(
                    Some(recorded),
                    &self.platform,
                    &self.runner,
                    &checkout,
                    &mut spec,
                ),
                None => bindings.prepare(&self.platform, &self.runner, &checkout, &mut spec),
            }
            .unwrap();
            assert_eq!(
                prepared.proxy.is_some(),
                sandbox::needs_proxy(client, &storage[0], || self.platform.secrets.status())
                    .unwrap()
            );
            let child = self
                .platform
                .sandbox
                .spawn(
                    self.platform.pty.as_ref(),
                    &spec,
                    &prepared.profile,
                    PtySize::new(80, 24, 0, 0).unwrap(),
                    Arc::new(Output),
                )
                .unwrap();
            let status = child.tree.wait(WAIT);
            let _ = child.control.close(Duration::ZERO);
            assert!(
                matches!(status, Ok(Some(ExitStatus::UnixCode { code: 0 }))),
                "sandbox command status {status:?}"
            );
        }
        fn reconcile(&self) -> Option<String> {
            sandbox::recover(
                self.platform.paths.as_ref(),
                &Mutex::new(()),
                self.written(),
                &self.state,
                Language::English,
            )
            .unwrap()
        }
        /// What the preparation of a Claude Code launch refuses one arrangement with.
        fn refusal(
            &self,
            recorded: Option<&Path>,
            project: &Path,
            config: Option<&Path>,
            storage: &[PathBuf],
        ) -> Option<String> {
            let mut spec = self.spec("exit 0");
            if let Some(config) = config {
                spec.env.set("CLAUDE_CONFIG_DIR", config);
            }
            let checkout = Checkout {
                project,
                ..self.checkout()
            };
            Bindings {
                client: AccountClient::ClaudeCode,
                owner: self.written(),
                storage,
                generation: &self.generation,
                state: &self.state,
                socket: &self.socket,
                executables: &[],
            }
            .prepare_recorded(recorded, &self.platform, &self.runner, &checkout, &mut spec)
            .err()
            .map(|error| error.to_string())
        }
    }

    #[test]
    fn commit_reaches_host_ref_and_runs_global_hook_with_owner_identity() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let f = Fixture::new();
        f.run("echo change > file; git add file; git commit -m assigned; test -f ran-hook");
        assert_eq!(
            git(&f.main, &["log", "-1", "--format=%an:%s", BRANCH]),
            "Sandbox Fixture:assigned"
        );
        assert_eq!(git(&f.main, &["show", "team/assigned:file"]), "change");
        assert_eq!(git(&f.main, &["log", "-1", "--format=%s"]), "base");
    }

    #[test]
    fn sibling_checkout_index_loose_refs_and_shared_config_are_read_only() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let f = Fixture::new();
        f.run(r#"
        for path in ../sibling/tracked ../main/tracked .git "$ADMIN/gitdir" "$ADMIN/commondir" "$ADMIN/config.worktree" \
            "$COMMON/worktrees/sibling/index" "$COMMON/config" "$COMMON/packed-refs" "$COMMON/refs/heads/team/sibling" \
            "$COMMON/logs/refs/heads/team/sibling" "$HOME/.gitconfig" "$SETTINGS" "$ADE_CONTROL_FILE"; do
            test -f "$path"
            if (echo changed >> "$path") 2>/dev/null; then exit 2; fi
        done
        if git update-ref refs/heads/team/sibling 0000000000000000000000000000000000000000; then exit 3; fi
    "#);
        assert_eq!(
            git(&f.main, &["rev-parse", "team/sibling"]),
            git(&f.main, &["rev-parse", "HEAD"])
        );
        assert_eq!(
            fs::read_to_string(f.home.join("project/sibling/tracked")).unwrap(),
            "original"
        );
    }

    #[test]
    fn new_loose_ref_can_shadow_a_packed_sibling_in_the_same_directory() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let f = Fixture::new();
        let packed = fs::read(f.common.join("packed-refs")).unwrap();
        assert!(!f.common.join("refs/heads/team/packed").exists());
        assert!(!f.common.join("logs/refs/heads/team/packed").exists());
        assert_eq!(
            git(&f.main, &["rev-parse", "team/packed"]),
            git(&f.main, &["rev-parse", "main"])
        );
        f.run("git commit --allow-empty -m change; git update-ref refs/heads/team/packed HEAD");
        assert_eq!(
            git(&f.main, &["rev-parse", "team/packed"]),
            git(&f.work, &["rev-parse", "HEAD"])
        );
        assert_ne!(
            git(&f.main, &["rev-parse", "main"]),
            git(&f.main, &["rev-parse", "team/packed"])
        );
        assert_eq!(fs::read(f.common.join("packed-refs")).unwrap(), packed);
        assert!(f.common.join("refs/heads/team/packed").is_file());
    }

    #[test]
    fn existing_packed_sibling_reflog_blocks_git_update_but_not_a_new_loose_file() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let f = Fixture::new();
        let log = f.common.join("logs/refs/heads/team/packed-logged");
        let before = fs::read(&log).unwrap();
        let packed = fs::read(f.common.join("packed-refs")).unwrap();
        assert!(!f.common.join("refs/heads/team/packed-logged").exists());
        f.run(
            r#"
            git commit --allow-empty -m change
            if git update-ref refs/heads/team/packed-logged HEAD; then exit 4; fi
            test "$(git rev-parse team/packed-logged)" = "$(git rev-parse main)"
            git rev-parse HEAD > "$COMMON/refs/heads/team/packed-logged"
        "#,
        );
        assert_eq!(
            git(&f.main, &["rev-parse", "team/packed-logged"]),
            git(&f.work, &["rev-parse", "HEAD"])
        );
        assert_eq!(fs::read(log).unwrap(), before);
        assert_eq!(fs::read(f.common.join("packed-refs")).unwrap(), packed);
    }

    #[test]
    fn fetch_updates_tracking_and_fetch_head_rebase_and_push_update_both_refs() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let f = Fixture::new();
        // The disposable remote lives inside the granted checkout, so local receive-pack
        // needs no extra filesystem grant.
        let remote = f.work.join("remote.git");
        git(&f.main, &["clone", "--bare", ".", remote.to_str().unwrap()]);
        git(&remote, &["branch", "-D", BRANCH]);
        git(
            &f.main,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        fs::write(f.main.join("upstream"), "upstream").unwrap();
        git(&f.main, &["add", "upstream"]);
        git(&f.main, &["commit", "-m", "upstream"]);
        git(&f.main, &["push", remote.to_str().unwrap(), "main"]);
        let upstream = git(&f.main, &["rev-parse", "main"]);
        f.run("echo work > local; git add local; git commit -m local; git fetch origin; git rebase origin/main; git push origin HEAD:refs/heads/team/assigned");
        assert!(
            fs::read_to_string(f.admin.join("FETCH_HEAD"))
                .unwrap()
                .contains(&upstream)
        );
        assert_eq!(git(&f.work, &["rev-parse", "origin/main"]), upstream);
        assert_eq!(git(&f.work, &["rev-parse", "HEAD^"]), upstream);
        let head = git(&f.work, &["rev-parse", "HEAD"]);
        assert_eq!(git(&remote, &["rev-parse", BRANCH]), head);
        assert_eq!(
            git(&f.main, &["rev-parse", "refs/remotes/origin/team/assigned"]),
            head
        );
    }

    #[test]
    fn private_home_and_tmp_refresh_between_generations() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let f = Fixture::new();
        let marker = format!("ade-{}", Uuid::now_v7());
        f.run(&format!(
            r#"
        test -t 0; test "$TMPDIR" = /tmp; test ! -e "$XDG_RUNTIME_DIR/unrelated"
        test -S "$XDG_RUNTIME_DIR/ade/core.sock"
        touch "$TMPDIR/{marker}" "$HOME/only-private" "$HOME/.claude/saved"
        test "$(cat "$SETTINGS")" = fixture
    "#
        ));
        assert!(!Path::new("/tmp").join(&marker).exists());
        assert!(!f.home.join("only-private").exists());
        assert!(f.home.join(".claude/saved").exists());
        assert_eq!(f.reconcile(), None);
        fs::write(f.home.join("later"), "new").unwrap();
        f.run("test -f \"$HOME/later\"; test ! -f \"$HOME/only-private\"");
    }

    #[test]
    fn atomic_metadata_replacement_merges_both_trust_entries_and_retains_conflicts() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let f = Fixture::new();
        let host = f.home.join(".claude.json");
        let main = f.main.to_str().unwrap();
        let work = f.work.to_str().unwrap();
        let mut base = json!({"projects":{(main):{"key":"old","removed":true},(work):{"key":"old","removed":true}}});
        fs::write(&host, base.to_string()).unwrap();
        let mut run = base.clone();
        for key in [main, work] {
            run["projects"][key] = json!({"key":"private-value","hasTrustDialogAccepted":true});
            base["projects"][key]["key"] = json!("host-value");
            base["projects"][key]["other"] = json!("concurrent");
        }
        fs::write(f.work.join("save"), run.to_string()).unwrap();
        f.run("cp save \"$HOME/.new\"; mv \"$HOME/.new\" \"$HOME/.claude.json\"");
        base["projects"]["unrelated"] = json!({"keep":true});
        base["top"] = json!("preserved");
        fs::write(&host, base.to_string()).unwrap();
        let notice = f.reconcile().unwrap();
        assert!(
            f.reconcile().is_none(),
            "recovery must not replay a conflict"
        );
        assert!(
            notice.contains("Claude Code settings changed both inside and outside the sandbox")
        );
        assert!(!notice.contains("private-value") && !notice.contains("host-value"));
        let index: Value =
            serde_json::from_slice(&fs::read(f.state.join("conflicts.json")).unwrap()).unwrap();
        for key in [main, work] {
            assert!(notice.contains(key) && notice.contains("key"));
            assert_eq!(index[key], json!(["key"]));
            base["projects"][key]
                .as_object_mut()
                .unwrap()
                .remove("removed");
            base["projects"][key]["hasTrustDialogAccepted"] = json!(true);
        }
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&host).unwrap()).unwrap(),
            base
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(f.state.join("home/.claude.json")).unwrap())
                .unwrap(),
            run
        );
        let mut next = f;
        next.state = next.state.with_file_name("next");
        next.run("cp \"$HOME/.claude.json\" restarted");
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(next.work.join("restarted")).unwrap())
                .unwrap(),
            base
        );
    }

    async fn receive(stream: &mut dyn ade_platform::IpcStream) -> Value {
        use tokio::io::AsyncReadExt;
        let len = stream.read_u32().await.unwrap() as usize;
        assert!((1..=65536).contains(&len));
        assert_eq!(stream.read_u8().await.unwrap(), 0);
        let mut body = vec![0; len - 1];
        stream.read_exact(&mut body).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }
    async fn send(stream: &mut dyn ade_platform::IpcStream, value: Value) {
        use tokio::io::AsyncWriteExt;
        let bytes = serde_json::to_vec(&value).unwrap();
        stream.write_u32((bytes.len() + 1) as u32).await.unwrap();
        stream.write_u8(0).await.unwrap();
        stream.write_all(&bytes).await.unwrap();
    }

    fn accept<T>(mut f: impl FnMut() -> std::io::Result<T>) -> T {
        let limit = Instant::now() + WAIT;
        loop {
            match f() {
                Ok(socket) => return socket,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < limit => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("fixture endpoint unavailable: {e}"),
            }
        }
    }

    // Exercise the installed protocol clients. The listener is a fixture, separate
    // from the full lifecycle's cgroup admission and grant checks.
    async fn serve(
        mut listener: Box<dyn ade_platform::IpcListener>,
        source: &str,
        sandbox: &dyn ade_platform::Sandbox,
    ) {
        for hook in [true, false] {
            let peer = listener.accept().await.unwrap();
            assert!(peer.peer.pid.is_some_and(|pid| pid > 0));
            let mut stream = peer.stream;
            let hello = receive(&mut *stream).await;
            let scheme = if hook { "peer" } else { "role-capability" };
            assert_eq!(hello["auth"]["scheme"], scheme);
            if !hook {
                assert!(hello["auth"]["proof"] == "fixture-only");
            }
            send(
                &mut *stream,
                json!({
                    "t":"welcome","protocol":1,"core":{"version":"1","instance_id":Uuid::now_v7().to_string(),
                        "boot":"fixture","state":"ready","started_at":"2026-01-01T00:00:00Z"},
                    "features":["control","agents"],"limits":ade_core::ipc::default_limits(),
                    "principal":{"kind":"role","via":scheme,"generation":1},"grants":[]
                }),
            ).await;
            if hook {
                let report = receive(&mut *stream).await;
                assert_eq!(report["op"], "adapter.report");
                assert_eq!(report["args"]["source"], source);
                assert_eq!(report["args"]["generation"], 1);
                if source == "codex_hook" {
                    let parent =
                        ade_core::homes::codex_process::parent_of(peer.peer.pid.unwrap()).unwrap();
                    let pid = sandbox.namespace_pid(parent.pid).unwrap();
                    assert_eq!(report["args"]["host"]["pid"], pid);
                    assert_eq!(report["args"]["host"]["start"], parent.start);
                }
            }
            let request = receive(&mut *stream).await;
            assert_eq!(
                request["op"],
                if hook {
                    "core.status"
                } else {
                    "control.context"
                }
            );
            send(
                &mut *stream,
                json!({"t":"res","id":request["id"],"ok":true,"ev":1,"result":{"principal":{"kind":"role"}}}),
            ).await;
        }
    }

    fn qualify(client: AccountClient, source: &str, script: &str) {
        let mut f = Fixture::new();
        let home = f.home.join(client.plain_home());
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("fixture-login"), "signed-in").unwrap();
        fs::write(home.join("fixture-trust"), f.work.to_str().unwrap()).unwrap();
        let mut spec = f.spec(&format!(
            r#"
        test "$(cat "$CLIENT/fixture-login")" = signed-in
        test "$(cat "$CLIENT/fixture-trust")" = "$PWD"
        touch "$CLIENT/session"
        {script}
        printf '{{}}' | "$ADE_CLI" --ade-hook {source} SessionStart
        "$ADE_CLI" --ade-cli context --json > role.json
        grep -q role role.json
    "#
        ));
        spec.env.set("CLIENT", &home);
        let mut storage = vec![home.clone()];
        match client {
            AccountClient::Codex => {
                spec.env.set("CODEX_HOME", &home);
                let shared = f.home.join("shared");
                for name in ["sessions", "archived_sessions", "sqlite"] {
                    let grant = shared.join(name);
                    fs::create_dir_all(&grant).unwrap();
                    if name == "sqlite" {
                        spec.env.set("CODEX_SQLITE_HOME", &grant);
                    } else {
                        ade_platform::fixture_fs::link_directory(&grant, &home.join(name)).unwrap();
                    }
                    storage.push(grant);
                }
            }
            AccountClient::QwenCode => {
                spec.env.set("QWEN_HOME", &home);
                let runtime = f.home.join("runtime");
                fs::create_dir(&runtime).unwrap();
                spec.env.set("QWEN_RUNTIME_DIR", &runtime);
                storage.push(runtime);
            }
            _ => (),
        }
        std::thread::scope(|scope| {
            let listener = f.listener.take().unwrap();
            let sandbox = f.platform.sandbox.clone();
            scope.spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async {
                        tokio::time::timeout(WAIT, serve(listener, source, sandbox.as_ref()))
                            .await
                            .unwrap();
                    });
            });
            f.client(client, spec, storage);
        });
        assert!(home.join("session").is_file());
    }

    #[test]
    fn claude_forwarder_and_scoped_cli() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        qualify(
            AccountClient::ClaudeCode,
            "claude_hook",
            "test -z \"$DBUS_SESSION_BUS_ADDRESS\"",
        );
    }
    #[test]
    fn codex_shared_session_links_and_sqlite_keep_parent_read_only() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        qualify(
            AccountClient::Codex,
            "codex_hook",
            r#"
        touch "$CODEX_HOME/sessions/one" "$CODEX_HOME/archived_sessions/two" "$CODEX_SQLITE_HOME/db"
        if touch "$HOME/shared/unrelated" 2>/dev/null; then exit 3; fi
    "#,
        );
    }
    #[test]
    fn qwen_runtime_and_client_home_are_both_writable() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        qualify(
            AccountClient::QwenCode,
            "qwen_hook",
            "touch \"$QWEN_RUNTIME_DIR/run\" \"$QWEN_HOME/login-refresh\"",
        );
    }
    #[test]
    fn proxy_uses_runtime_bus_without_an_explicit_address() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        // Give a separate process a disposable session bus at the conventional
        // path. No secrets daemon or vendor client is needed for proxy startup.
        if std::env::var_os("ADE_FIXTURE_RUNTIME_BUS").is_none() {
            let root = tempfile::tempdir_in("/tmp").unwrap();
            let config = root.path().join("bus.conf");
            fs::write(
                &config,
                format!(
                    r#"<busconfig><type>session</type><listen>unix:path={}/bus</listen>
                <policy context="default"><allow user="*"/><allow send_destination="*"/>
                <allow receive_sender="*"/></policy></busconfig>"#,
                    root.path().display()
                ),
            )
            .unwrap();
            let status = Command::new("dbus-run-session")
                .arg(format!("--config-file={}", config.display()))
                .args(["--", "env", "-u", "DBUS_SESSION_BUS_ADDRESS"])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "linux::proxy_uses_runtime_bus_without_an_explicit_address",
                ])
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", root.path())
                .env("XDG_RUNTIME_DIR", root.path())
                .env("ADE_FIXTURE_RUNTIME_BUS", "yes")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        assert!(std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none());
        let state = tempfile::tempdir_in("/tmp").unwrap();
        let platform = ade_platform::native(PlatformConfig {
            root_override: Some(state.path().into()),
            instance_suffix: Some("runtimebus".into()),
            ..Default::default()
        })
        .unwrap();
        let proxy = sandbox::start_proxy(&platform).unwrap();
        assert!(platform.sandbox.is_socket(proxy.socket()));
    }

    #[test]
    fn antigravity_uses_filtered_secret_service() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        if std::env::var_os("ADE_FIXTURE_PRIVATE_BUS").is_none() {
            let root = tempfile::tempdir().unwrap();
            let status=Command::new("dbus-run-session").args(["--","sh","-ec",r#"
            mkdir -m 700 "$XDG_RUNTIME_DIR"
            printf %s disposable | gnome-keyring-daemon --daemonize --unlock --components=secrets >/dev/null
            gdbus wait --session --timeout=5 org.freedesktop.secrets
            gdbus call --session --dest org.freedesktop.secrets --object-path /org/freedesktop/secrets \
                --method org.freedesktop.Secret.Service.SetAlias default /org/freedesktop/secrets/collection/login >/dev/null
            exec "$1" --exact linux::antigravity_uses_filtered_secret_service
        "#,"fixture"]).arg(std::env::current_exe().unwrap()).env_clear().env("PATH","/usr/bin:/bin")
            .env("HOME",root.path()).env("XDG_RUNTIME_DIR",root.path().join("run"))
            .env("ADE_FIXTURE_PRIVATE_BUS","yes").status().unwrap();
            assert!(status.success());
            return;
        }
        qualify(
            AccountClient::Antigravity,
            "antigravity_hook",
            r#"
        gdbus call --session --timeout 3 --dest org.freedesktop.secrets --object-path /org/freedesktop/secrets \
          --method org.freedesktop.Secret.Service.ReadAlias default | grep -q /org/freedesktop/secrets/collection/login
        if gdbus call --session --timeout 3 --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
          --method org.freedesktop.DBus.RequestName org.example.Unrelated 0 >/dev/null 2>&1; then exit 3; fi
    "#,
        );
    }

    #[test]
    fn client_network_reaches_a_host_http_endpoint() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let f = Fixture::new();
        let listener = TcpListener::bind(("127.0.0.1", 47189)).unwrap();
        listener.set_nonblocking(true).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let (mut connection, _) = accept(|| listener.accept());
                connection.set_read_timeout(Some(WAIT)).unwrap();
                let mut request = [0; 4];
                connection.read_exact(&mut request).unwrap();
                assert_eq!(&request, b"GET ");
                let mut headers = Vec::new();
                while !headers.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    connection.read_exact(&mut byte).unwrap();
                    headers.push(byte[0]);
                    assert!(headers.len() < 8192);
                }
                connection
                    .write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .unwrap();
            });
            f.run("test \"$(curl --fail --max-time 5 http://127.0.0.1:47189/)\" = ok");
        });
    }

    #[test]
    fn redirected_git_directory_and_detached_checkout_are_refused() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let f = Fixture::new();
        let target = f.common.join("refs/remotes");
        ade_platform::fixture_fs::link_directory(&f.home, &target).unwrap();
        let mut spec = f.spec("exit 0");
        let storage = vec![f.home.join(".claude")];
        let bindings = Bindings {
            client: AccountClient::ClaudeCode,
            owner: &f.home,
            storage: &storage,
            generation: &f.generation,
            state: &f.state,
            socket: &f.socket,
            executables: &[],
        };
        assert!(
            bindings
                .prepare(&f.platform, &f.runner, &f.checkout(), &mut spec)
                .is_err()
        );
        fs::remove_file(&target).unwrap();
        git(&f.work, &["checkout", "--detach"]);
        assert!(f.checkout().validate(&f.runner).is_err());
    }

    #[test]
    fn claude_default_home_starts_behind_a_linked_home() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let f = Fixture::build(Layout::Linked);
        f.run(&format!(
            r#"
        test "$HOME" = "{written}"; test "$(cd "$HOME" && pwd -P)" = "{home}"
        touch "$HOME/only-private" "$HOME/.claude/saved"
        test "$(cat "$SETTINGS")" = fixture
    "#,
            written = f.written().display(),
            home = f.home.display(),
        ));
        assert!(!f.home.join("only-private").exists());
        assert!(f.home.join(".claude/saved").exists());
        assert_eq!(f.reconcile(), None);
    }

    #[test]
    fn codex_home_starts_behind_a_linked_home() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let f = Fixture::build(Layout::Linked);
        let storage = f.home.join(".codex");
        fs::create_dir(&storage).unwrap();
        let spec = f.spec(r#"touch "$HOME/.codex/saved""#);
        f.client(AccountClient::Codex, spec, vec![storage.clone()]);
        assert!(storage.join("saved").exists());
    }

    #[test]
    fn linked_home_still_refuses_redirected_paths() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        const MOVED: Option<&str> = Some("A sandbox path was moved or redirected");
        const OTHER_HOME: Option<&str> =
            Some("The client home does not match the selected account or overlaps the repository");
        let link = |target: &str, path: &Path| {
            ade_platform::fixture_fs::link_directory(Path::new(target), path).unwrap();
        };
        let f = Fixture::build(Layout::Linked);
        let record = Some(f.written());
        let claude = [f.home.join(".claude")];
        assert_eq!(f.refusal(record, &f.main, None, &claude), None);

        let project = f.home.join("project-link");
        link("project/main", &project);
        assert_eq!(f.refusal(record, &project, None, &claude).as_deref(), MOVED);
        // The exception stops at the home.
        let spelled = f.written().join("project/main");
        assert_eq!(f.refusal(record, &spelled, None, &claude).as_deref(), MOVED);

        let account = f.home.join("account-link");
        fs::create_dir(f.home.join("account-real")).unwrap();
        link("account-real", &account);
        assert_eq!(
            f.refusal(
                record,
                &f.main,
                Some(&account),
                std::slice::from_ref(&account)
            )
            .as_deref(),
            OTHER_HOME
        );

        let grant = f.home.join("grant-link");
        link(".claude", &grant);
        let grants = [claude[0].clone(), grant];
        assert_eq!(f.refusal(record, &f.main, None, &grants).as_deref(), MOVED);

        // Another record, and a lookup that failed.
        let another = f.home.join("project");
        for record in [Some(another.as_path()), None] {
            assert_eq!(f.refusal(record, &f.main, None, &claude).as_deref(), MOVED);
        }

        // A link below the home, on the way to the launch's own folders.
        fs::rename(f.home.join(".local"), f.home.join("elsewhere")).unwrap();
        link("elsewhere", &f.home.join(".local"));
        assert_eq!(f.refusal(record, &f.main, None, &claude).as_deref(), MOVED);

        // A writable home is refused when nothing else the launch protects is inside it.
        let f = Fixture::build(Layout::LinkedProjectOutside);
        let record = Some(f.written());
        let claude = [f.home.join(".claude")];
        assert_eq!(f.refusal(record, &f.main, None, &claude), None);
        assert_eq!(
            f.refusal(
                record,
                &f.main,
                Some(&f.home),
                std::slice::from_ref(&f.home)
            )
            .as_deref(),
            OTHER_HOME
        );
    }
}
