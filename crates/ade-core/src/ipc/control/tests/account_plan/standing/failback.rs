//! An agent goes back to the account that it left at a limit once that one has reset
//! (docs/contracts/pick.md, "Failback").
use super::*;

/// Several looks at the tab and at the gates.
const LONG_ENOUGH: Duration = Duration::from_millis(1_500);

/// Another agent on the first account shows the window that began with the reset. The status line
/// says nothing about the sign-in, so a return has to ask the client.
fn has_room_again(core: &Core, pair: &Pair, reset: i64) {
    core.service().accounts.proofs.age(2 * MINUTE);
    under_lock(core, || {
        pair.first.reading(core, 20, reset + FIVE_HOURS);
        core.db()
            .execute(
                "UPDATE account_readings
                 SET reading = json_remove(json_set(reading, '$.source', 'claude_statusline'), '$.asked_at')
                 WHERE account_id = ?1",
                [&pair.first.id],
            )
            .unwrap();
    });
}

/// The agent runs well where it is. A new session on the first account would leave its conversation
/// behind for one answer that did not come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_return_waits_for_a_silent_client_and_keeps_the_conversation() {
    if !require_probe() {
        return;
    }
    let mut core = looks_often("");
    let vendor = with_readings(&mut core);
    // A new session could begin there: its pack has a place, as in a real project.
    let packs = pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let reset = now() / 1_000 * 1_000 + 6_000;
    let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first]);
    let terminal = json!({"id": first["terminal"]["id"], "generation": 2});
    wait("the recorded window reset", || {
        (now() > reset).then_some(())
    })
    .await;
    has_room_again(&core, &pair, reset);
    let asked = vendor.asked_of(&pair.first);
    report_idle(&mut peer, &terminal, &second).await;
    wait("the question to the first account", || {
        check_gates(&core, &pair.project);
        (vendor.asked_of(&pair.first) > asked).then_some(())
    })
    .await;
    for _ in 0..5 {
        check_gates(&core, &pair.project);
        tokio::time::sleep(LONG_ENOUGH / 5).await;
    }
    assert_eq!(packs.load(Ordering::Acquire), 0, "no handover was begun");
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &terminal, 2).is_some());
    assert_eq!(vendor.asked_of(&pair.first), asked + 1, "it is asked later");
    assert!(pending_failback(&core, &first), "the return is still due");

    vendor.says(20, reset + FIVE_HOURS);
    assert_resume(&last_launch(&core), &pair.first, &second);
}

mod sandbox {
    use super::*;
    use crate::pick::after_choice;
    use ade_platform::{
        CanonicalPath, EndpointAddress, ExactSurvivor, KillOutcome, LaunchSpec, MountAccess,
        PipedChild, PipedStdio, ProcessIdentity, ProcessIn, ProcessSupervisor, ProcessTree,
        PtySystem, Sandbox, SandboxCapability, SandboxMount, SandboxProfile, Survivors, UserId,
    };

    // The core prepares Linux mounts. The fixture records them and starts the fake client.
    #[derive(Default)]
    struct MountingSandbox(Mutex<Vec<Vec<PathBuf>>>);

    impl Sandbox for MountingSandbox {
        fn capability(&self) -> SandboxCapability {
            SandboxCapability::Bubblewrap {
                program: PathBuf::from("fixture-bwrap"),
                version: "fixture".into(),
            }
        }

        fn worktree_unavailable(&self, _: &dyn PtySystem, _: bool) -> Option<&'static str> {
            None
        }

        fn is_socket(&self, _: &Path) -> bool {
            true
        }

        fn wrap(
            &self,
            spec: &LaunchSpec,
            profile: &SandboxProfile,
        ) -> Result<LaunchSpec, PlatformError> {
            let writable = profile.mounts.iter().filter_map(|mount| match mount {
                SandboxMount::Bind {
                    source,
                    access: MountAccess::ReadWrite,
                    ..
                } => Some(source.clone()),
                _ => None,
            });
            self.0.lock().unwrap().push(writable.collect());
            Ok(spec.clone())
        }

        fn confirm(
            &self,
            _: &LaunchSpec,
            _: &dyn ProcessTree,
        ) -> Result<Option<u32>, PlatformError> {
            Ok(None)
        }
    }

    const GIT_FOLDER: &str = "ADE_FAILBACK_FIXTURE_GIT_FOLDER";

    // A fake piped program receives its environment but cannot read the launch's cwd.
    struct GitFolder(Arc<dyn ProcessSupervisor>);

    impl ProcessSupervisor for GitFolder {
        fn recorded_cgroup_contains(&self, path: &str, pid: u32) -> Option<bool> {
            self.0.recorded_cgroup_contains(path, pid)
        }

        fn spawn_piped(
            &self,
            spec: &LaunchSpec,
            stdio: PipedStdio,
        ) -> Result<PipedChild, PlatformError> {
            let mut spec = spec.clone();
            spec.env.set(GIT_FOLDER, &spec.cwd);
            self.0.spawn_piped(&spec, stdio)
        }

        fn find_survivors(
            &self,
            recorded: &[RecordedTree],
        ) -> Result<Vec<Survivors>, PlatformError> {
            self.0.find_survivors(recorded)
        }

        fn kill_survivor(&self, survivor: &ExactSurvivor) -> Result<KillOutcome, PlatformError> {
            self.0.kill_survivor(survivor)
        }

        fn current(&self) -> Result<ProcessIdentity, PlatformError> {
            self.0.current()
        }

        fn boot_id(&self) -> BootId {
            self.0.boot_id()
        }

        fn current_user(&self) -> UserId {
            self.0.current_user()
        }

        fn processes_in(&self, dir: &CanonicalPath) -> Option<Vec<ProcessIn>> {
            self.0.processes_in(dir)
        }
    }

    fn git(folder: &Path) -> std::process::Command {
        let mut command = std::process::Command::new("/usr/bin/git");
        command
            .current_dir(folder)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
            ]);
        command
    }

    fn setup_git(folder: &Path, args: &[&str]) {
        let output = git(folder).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "Git fixture failed at {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn linked_checkout(core: &Core, project: &str) -> (String, PathBuf, PathBuf) {
        let main = core.root.path().canonicalize().unwrap().join("team");
        let common = main.join(".git");
        let work = main.with_file_name(".worktrees").join("team/idle");
        setup_git(&main, &["init", "-b", "main"]);
        setup_git(&main, &["commit", "--allow-empty", "-m", "fixture"]);
        setup_git(
            &main,
            &["worktree", "add", "-b", "idle", work.to_str().unwrap()],
        );
        fs::write(common.join("info/exclude"), ".adehq/\n").unwrap();

        let service = core.service();
        let paths = service.platform.paths.as_ref();
        let canonical = paths.canonicalize(&work).unwrap();
        let admin = paths.canonicalize(&common.join("worktrees/idle")).unwrap();
        let id = Uuid::now_v7().to_string();
        let seen = now();
        under_lock(core, || {
            core.db().execute(
                "INSERT INTO worktrees (id, project_id, path, canonical_path, file_id, admin_dir,
                     location, origin, branch, state, created_at, updated_at, seen_at)
                 VALUES (?1, ?2, ?3, ?3, ?4, ?5, 'sibling', 'ade', 'idle', 'ready', ?6, ?6, ?6)",
                params![id, project, canonical.as_str(), paths.file_id(&work).unwrap().as_str(),
                        admin.as_str(), seen],
            ).unwrap();
        });
        (id, work, common.join("logs/refs/remotes"))
    }

    fn enforce(core: &Core, project: &str) {
        let service = core.service();
        service
            .pty
            .test_enforce_gate_scope(&service, GateScope::Project(project.into()));
    }

    fn observe_choices(project: String, choices: Arc<Mutex<Vec<String>>>) {
        let again = project.clone();
        after_choice::set(&project, move |account| {
            choices.lock().unwrap().push(account.into());
            observe_choices(again, choices);
        });
    }

    async fn idle_failback(redirected: bool) {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test exercises Linux bubblewrap sandbox behavior",
            );
            return;
        }
        let mounts = Arc::new(MountingSandbox::default());
        let installed = mounts.clone();
        let mut core = Core::start_fixture_with_platform(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
            |platform, machine, bin| {
                let git_executable = bin.join("git");
                fs::write(&git_executable, "").unwrap();
                machine.register_program(
                    &git_executable,
                    Arc::new(|ctx: ProcCtx, args| {
                        let cwd = ctx.environment().get(OsStr::new(GIT_FOLDER)).unwrap();
                        let output = git(Path::new(cwd)).args(args).output().unwrap();
                        ctx.write_out(&output.stdout).unwrap();
                        ctx.exit(output.status.code().unwrap_or(1) as u32);
                    }),
                );
                platform.processes = Arc::new(GitFolder(platform.processes.clone()));
                platform.sandbox = installed;
            },
        );
        core.service().pty.test_park_periodic_gate_checks();
        core.service().pty.test_queue_turn_gates();
        let vendor = with_readings(&mut core);
        let mut owner = core.owner().await;
        let EndpointAddress::UnixSocket(socket) = core.service().platform.ipc.address().unwrap()
        else {
            panic!("The Linux fixture uses a Unix socket");
        };
        // The fake endpoint is already listening in memory. Mount preparation needs its path.
        fs::write(socket, "").unwrap();
        let pair = Pair::claude(&core, &mut owner, false).await;
        let spare =
            Account::register(&core, &mut owner, "spare", AccountClient::ClaudeCode, false).await;
        let reset = now() + FIVE_HOURS;
        spare.reading(&core, 20, reset);
        plan(
            &core,
            &pair.project,
            &[(&pair.first, None), (&pair.second, None), (&spare, None)],
            &[],
            true,
        );
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
        let (worktree, work, remotes) = linked_checkout(&core, &pair.project);
        let response = owner
            .mutation(
                "agent.start",
                json!({
                    "project_id": pair.project, "role": {"key":"worker","title":"worker"},
                    "client": "claude_code", "account_id": pair.first.id, "sandbox": "worktree",
                    "cwd": {"kind":"worktree","worktree_id":worktree}, "control": {"set":"worker"}
                }),
                Uuid::now_v7(),
            )
            .await;
        let started = ok(&response);
        assert_eq!(started["terminal"]["agent"]["sandbox"], "worktree");
        let first = last_launch(&core);
        let mut peer = verified_claude(&core, &started["terminal"], &first, false).await;
        idle(&core, &mut peer, &started["terminal"], &first).await;
        pair.first.reading(&core, 100, reset);
        check_gates(&core, &pair.project);
        let away = last_launch(&core);
        assert_resume(&away, &pair.second, &first);
        let terminal = json!({"id":started["terminal"]["id"],"generation":2});
        let mut peer = verified_claude(&core, &terminal, &away, true).await;
        wait("the first move to settle", || {
            (move_states(&core, &terminal) == ["done"]).then_some(())
        })
        .await;
        assert!(pending_failback(&core, started));
        {
            let mounted = mounts.0.lock().unwrap();
            assert_eq!(mounted.len(), 2);
            assert!(
                mounted
                    .iter()
                    .all(|sources| sources.contains(&work) && sources.contains(&remotes))
            );
        }

        // The first home has a different transcript for this session, so returning needs a handover.
        fs::write(
            transcript(&first),
            "{\"type\":\"user\",\"message\":{\"content\":\"Another transcript\"}}\n",
        )
        .unwrap();
        if redirected {
            let elsewhere = core.root.path().join("redirected-remotes");
            fs::create_dir(&elsewhere).unwrap();
            fs::remove_dir(&remotes).unwrap();
            ade_platform::fixture_fs::link_directory(&elsewhere, &remotes).unwrap();
        }
        idle(&core, &mut peer, &terminal, &away).await;
        let role = started["role"]["id"].as_str().unwrap();
        let db = core.db();
        let decisions = || {
            db.query_row(
                "SELECT count(*) FROM pick_history WHERE role_id = ?1",
                [role],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
        };
        let before = decisions();
        let choices = Arc::new(Mutex::new(Vec::new()));
        observe_choices(pair.project.clone(), choices.clone());
        under_lock(&core, || {
            keep_model::window_ends(&core, &pair.first, started, 1)
        });
        vendor.says(20, now() + FIVE_HOURS);
        enforce(&core, &pair.project);
        after_choice::set(&pair.project, |_| {});
        after_choice::run(&pair.project, "");

        if !redirected {
            let back = last_launch(&core);
            assert_home(&back, &pair.first);
            assert_ne!(back.session, away.session);
            let incoming = json!({"id":terminal["id"],"generation":3});
            let _peer = verified_claude(&core, &incoming, &back, false).await;
            wait("the intact handover to finish", || {
                let count: i64 = db
                    .query_row(
                        "SELECT count(*) FROM role_handovers WHERE role_id = ?1
                     AND from_generation = 2 AND to_generation = 3 AND phase = 'done'",
                        [role],
                        |row| row.get(0),
                    )
                    .unwrap();
                (count == 1).then_some(())
            })
            .await;
            let mounted = mounts.0.lock().unwrap();
            assert_eq!(mounted.len(), 3);
            assert!(mounted[2].contains(&work) && mounted[2].contains(&remotes));
            assert_no_launch(&core);
            return;
        }

        let handovers: Vec<(String, Option<String>)> = db
            .prepare("SELECT phase, failure FROM role_handovers WHERE role_id = ?1")
            .unwrap()
            .query_map([role], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            handovers.is_empty(),
            "redirected mount was admitted: {handovers:?}"
        );
        assert_eq!(decisions(), before, "a pick decision was recorded");
        // Only an unadmitted handover refusal reaches return_later from the handover branch.
        let refusals: Vec<Value> = core
            .trace
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.stage == Stage::Core("account.return_refused"))
            .map(|event| serde_json::from_str(&event.tag).unwrap())
            .collect();
        assert_eq!(refusals.len(), 1, "{refusals:?}");
        assert_eq!(refusals[0]["code"], "spawn_failed", "{refusals:?}");
        assert_eq!(refusals[0]["terminal_id"], terminal["id"]);
        {
            let choices = choices.lock().unwrap();
            assert!(!choices.is_empty());
            assert!(
                choices.iter().all(|account| *account == pair.first.id),
                "{choices:?}"
            );
        }
        assert!(pending_failback(&core, started), "the return is still due");
        assert!(terminal_generation(&core, &terminal, 2).is_some());
        assert!(core.machine.identity_of(away.pid).is_some());
        assert_eq!(
            adapter(&core, &terminal).unwrap()["binding"]["session"]["id"],
            away.session
        );
        assert_eq!(mounts.0.lock().unwrap().len(), 2);
        assert_no_launch(&core);

        let attached = dispatch_wake::terminal_call(
            &mut owner,
            "terminal.attach",
            json!({"terminal_id":terminal["id"],"mode":"control"}),
        )
        .await;
        let written = dispatch_wake::terminal_call(
            &mut owner,
            "terminal.input",
            json!({"stream":attached["stream"],"expect_generation":2,"data":"YQ=="}),
        )
        .await;
        assert_eq!(written["written"], 1);
        wait("input reaches the outgoing agent", || {
            (away.input_bytes.load(Ordering::Acquire) == 1).then_some(())
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_idle_failback_handover_uses_intact_sandbox_mounts() {
        idle_failback(false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_idle_failback_refuses_a_redirected_sandbox_mount_before_admission() {
        idle_failback(true).await;
    }
}
