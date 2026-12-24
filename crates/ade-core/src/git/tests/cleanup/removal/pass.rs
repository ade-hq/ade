//! The automatic pass over the folders of a project (core-ipc.md 4.4.9), on real repositories.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

use ade_platform::{
    BootId, CanonicalPath, ExactSurvivor, KillOutcome, LaunchSpec, PipedChild, PipedStdio,
    Platform, PlatformError, ProcessIdentity, ProcessIn, ProcessSupervisor, RecordedTree, UserId,
};

use super::*;
use crate::store::DAY;
use crate::supervisor::settings::CleanupSettings;
use crate::wire::worktrees::CleanupPass;

const AUTOMATIC: CleanupSettings = CleanupSettings {
    mode: CleanupMode::Automatic,
    project_mode: CleanupProjectMode::Inherit,
    days: 3,
};

/// A system that cannot tell which programs work in a folder, as macOS is.
struct Untold(Arc<dyn ProcessSupervisor>);

impl ProcessSupervisor for Untold {
    fn recorded_cgroup_contains(&self, path: &str, pid: u32) -> Option<bool> {
        self.0.recorded_cgroup_contains(path, pid)
    }

    fn spawn_piped(
        &self,
        spec: &LaunchSpec,
        stdio: PipedStdio,
    ) -> Result<PipedChild, PlatformError> {
        self.0.spawn_piped(spec, stdio)
    }

    fn find_survivors(
        &self,
        recorded: &[RecordedTree],
    ) -> Result<Vec<ade_platform::Survivors>, PlatformError> {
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

    fn processes_in(&self, _dir: &CanonicalPath) -> Option<Vec<ProcessIn>> {
        None
    }
}

fn counts(reasons: &[(&str, u64)]) -> BTreeMap<String, u64> {
    reasons
        .iter()
        .map(|(reason, count)| ((*reason).to_owned(), *count))
        .collect()
}

impl Case {
    /// Its task closed long ago, and nothing keeps it.
    fn finished(&self, task: &str) -> Folder {
        let folder = self.folder(task);
        self.closes(&folder, now() - 9 * DAY);
        folder
    }

    fn try_pass(
        &self,
        context: &GitContext<'_>,
        settings: &dyn Fn() -> CleanupSettings,
        stopping: &dyn Fn() -> bool,
    ) -> Result<Option<CleanupPass>, Error> {
        cleanup_pass(context, &self.project.id, &Watch { settings, stopping })
    }

    /// A pass that nobody disturbs. Its result is the stored one, and it is told to everybody.
    #[track_caller]
    fn pass(&self, settings: CleanupSettings) -> CleanupPass {
        let told = Mutex::new(Vec::new());
        let publish = |event: SubscriptionData| {
            if let SubscriptionData::WorktreeCleanupPassed {
                project_id,
                last_pass,
            } = event
            {
                told.lock().unwrap().push((project_id, last_pass));
            }
        };
        let mut context = self.context();
        context.publish = &publish;
        let pass = self
            .try_pass(&context, &|| settings, &|| false)
            .unwrap()
            .expect("nobody stopped it");
        assert_eq!(self.stored_pass().as_ref(), Some(&pass));
        assert_eq!(
            told.into_inner().unwrap(),
            [(self.project.id.clone(), pass.clone())]
        );
        pass
    }

    fn stored_pass(&self) -> Option<CleanupPass> {
        let store = self.store.lock().unwrap();
        store.cleanup_pass(&self.project.id).unwrap()
    }
}

/// Every reason of the table keeps its folder, with each file in it, and the stored counts name it.
/// Only the folder that nothing keeps goes, and its branch stays.
#[test]
fn every_reason_keeps_its_folder_from_the_pass() {
    let Some(case) = Case::with_files(&[("tracked.txt", "one\n"), (".gitignore", ".env\n")])
        .and_then(Case::where_programs_are_told)
    else {
        return;
    };
    let gone = case.finished("gone");
    let mut kept = Vec::new();

    let folder = case.finished("pinned");
    case.pin(&folder, true);
    kept.push(folder);

    let path = case.f.projects.as_path().join("external");
    case.f.add(&path, "external");
    kept.push(case.listed("external", path));

    let busy = case.finished("busy");

    let folder = case.finished("in-use");
    case.tab(&folder, true);
    kept.push(folder);

    let folder = case.finished("may-be-in-use");
    case.tab(&folder, false);
    kept.push(folder);

    let folder = case.finished("outside-program");
    let program = Program::start(&folder.path);
    kept.push(folder);

    let folder = case.finished("will-resume");
    case.recovering(&folder);
    kept.push(folder);

    let folder = case.finished("task-open");
    case.task(&folder, None);
    kept.push(folder);

    let folder = case.finished("run-folder");
    case.run_in(&folder);
    kept.push(folder);

    let folder = case.finished("locked");
    case.lock(&folder, "mine");
    kept.push(folder);

    let folder = case.finished("submodules");
    case.submodule(&folder);
    kept.push(folder);

    let folder = case.finished("uncommitted");
    write(&folder.path.join("notes.txt"), "mine\n");
    kept.push(folder);

    // A commit after the merge that is nowhere else, and one that was pushed.
    let folder = case.folder("after-the-merge");
    let merged = case.commit(&folder.path, "merged\n");
    let task = case.closes(&folder, now() - 9 * DAY);
    case.squashed(&task, &merged, &case.head(&case.f.repo), 5);
    case.commit(&folder.path, "one more\n");
    kept.push(folder);
    let folder = case.finished("after-the-close");
    case.commit(&folder.path, "one more\n");
    case.push(&folder, "after-the-close");
    kept.push(folder);

    for name in ["not-in-main", "pushed-only"] {
        let folder = case.folder(name);
        case.commit(&folder.path, "own work\n");
        if name == "pushed-only" {
            case.push(&folder, name);
        }
        case.closes(&folder, now() - 9 * DAY);
        kept.push(folder);
    }

    let folder = case.finished("ignored-files");
    write(&folder.path.join(".env"), "KEY=mine\n");
    kept.push(folder);

    let path = case.f.target("by-hand");
    case.f.add(&path, "by-hand");
    let folder = case.listed("by-hand", path);
    case.closes(&folder, now() - 9 * DAY);
    kept.push(folder);

    kept.push(case.folder("no-task"));

    let folder = case.finished("removal-failed");
    case.git_does("true", 0);
    case.remove_by_list(&folder).unwrap_err();
    case.git_as_always();
    kept.push(folder);

    let folder = case.folder("waiting");
    case.closes(&folder, now() - 3 * DAY + 600_000);
    kept.push(folder);

    let folder = case.finished("not-checked");
    let index = case.f.repo.join(".git/worktrees/not-checked/index");
    fs::write(&index, "not an index").unwrap();
    kept.push(folder);

    let missing = case.finished("missing");
    let away = case.f.root.path().join("away");
    fs::rename(&missing.path, &away).unwrap();

    let before: Vec<_> = kept.iter().map(files).collect();
    let settings = || {
        // The start of the pass settles a row that no operation holds, so it is busy only now.
        case.state(&busy, "removing");
        AUTOMATIC
    };
    let pass = case
        .try_pass(&case.context(), &settings, &|| false)
        .unwrap()
        .unwrap();
    assert_eq!(
        pass.kept,
        counts(&[
            ("busy", 1),
            ("changed_since_close", 2),
            ("external", 1),
            ("ignored_files", 1),
            ("in_use", 1),
            ("locked", 1),
            ("may_be_in_use", 1),
            ("missing", 1),
            ("no_closed_task", 1),
            ("not_by_ade", 1),
            ("not_checked", 1),
            ("not_in_main", 1),
            ("outside_program", 1),
            ("pinned", 1),
            ("pushed_only", 1),
            ("removal_failed", 1),
            ("run_folder", 1),
            ("submodules", 1),
            ("task_open", 1),
            ("uncommitted", 1),
            ("waiting", 1),
            ("will_resume", 1),
        ])
    );
    assert_eq!(
        (pass.mode, pass.removed, pass.removable),
        (CleanupMode::Automatic, 1, 0)
    );
    assert!(pass.freed_bytes.is_some(), "{pass:?}");
    for (folder, before) in kept.iter().zip(before) {
        assert_eq!(files(folder), before, "{}", folder.path.display());
    }
    assert!(busy.path.join("tracked.txt").is_file());
    assert!(away.join("tracked.txt").is_file());
    assert!(case.f.repo.join("tracked.txt").is_file());
    drop(program);

    assert!(!gone.path.exists());
    assert!(case.branch("gone").is_some());
    let entries = case.log(None, None).entries;
    let removed: Vec<_> = entries
        .iter()
        .filter(|entry| entry.outcome == RemovalOutcome::Removed)
        .collect();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].by, RemovedBy::Automatic);
    assert_eq!(removed[0].branch.as_deref(), Some("gone"));
    assert_eq!(removed[0].freed_bytes, pass.freed_bytes);
    // It is the core's own request in the owner's name, which no device can lose.
    let principal: String = case
        .db()
        .query_row(
            "SELECT principal FROM operations WHERE op_id = ?1",
            [&removed[0].op_id],
            |row| row.get(0),
        )
        .unwrap();
    let principal: Principal = serde_json::from_str(&principal).unwrap();
    assert_eq!(principal.kind, PrincipalKind::Owner);
    assert_eq!(principal.device_id, None);
}

impl Case {
    /// The folder that Git lists on this branch.
    fn listed(&self, branch: &str, path: PathBuf) -> Folder {
        let listed = self.refresh().worktrees;
        let row = listed
            .into_iter()
            .find(|row| row.branch.as_deref() == Some(branch));
        Folder {
            id: row.unwrap().id,
            path,
        }
    }
}

/// A record of this moment matches the folder whatever happened in it since the close. So the pass
/// that writes one leaves the folder alone, and only a later one can compare them.
#[test]
fn a_folder_without_a_record_is_only_recorded_by_the_pass_that_finds_it() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let no_days = CleanupSettings {
        days: 0,
        ..AUTOMATIC
    };
    let folder = case.done("at-once");
    assert_eq!(case.close_record(&folder), Value::Null);
    let pass = case.pass(no_days);
    assert_eq!((pass.removed, pass.removable), (0, 0));
    assert_eq!(pass.kept, counts(&[("waiting", 1)]));
    assert!(folder.path.join("tracked.txt").is_file());
    assert_eq!(case.close_record(&folder)["branch"], "at-once");
    assert_eq!(case.pass(no_days).removed, 1);
    assert!(!folder.path.exists());

    // Somebody goes on in the folder between the two passes.
    let folder = case.done("goes-on");
    case.pass(no_days);
    case.f.git(&folder.path, &["switch", "-c", "next"]);
    let pass = case.pass(no_days);
    assert_eq!(pass.kept, counts(&[("changed_since_close", 1)]));
    case.f.git(&folder.path, &["switch", "goes-on"]);
    assert_eq!(case.pass(no_days).removed, 1);

    // A folder from before the update waits its days from the record.
    let folder = case.done("old");
    for _ in 0..2 {
        let pass = case.pass(AUTOMATIC);
        assert_eq!(pass.removed, 0);
        assert_eq!(pass.kept, counts(&[("waiting", 1)]));
    }
    case.recorded_at(&folder, now() - 3 * DAY);
    assert_eq!(case.pass(AUTOMATIC).removed, 1);
    assert!(!folder.path.exists());
}

#[test]
fn the_mode_says_what_a_pass_does() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let free = case.finished("free");
    let suggest = CleanupSettings::default();
    let pass = case.pass(suggest);
    assert_eq!(pass.mode, CleanupMode::Suggest);
    assert_eq!((pass.removed, pass.removable), (0, 1));
    assert_eq!(pass.freed_bytes, Some(0));
    assert_eq!(pass.kept, counts(&[]));

    // It is off: the pass writes the record that is missing, and looks into no folder.
    let new = case.done("new");
    case.git_recorded();
    let pass = case.pass(CleanupSettings {
        mode: CleanupMode::Off,
        ..suggest
    });
    let commands = case.commands();
    case.git_as_always();
    assert!(
        !commands
            .iter()
            .flatten()
            .any(|argument| argument == "status")
    );
    assert_eq!(pass.mode, CleanupMode::Off);
    assert_eq!((pass.removed, pass.removable), (0, 0));
    assert_eq!(pass.kept, counts(&[]));
    assert_eq!(case.close_record(&new)["branch"], "new");
    assert!(free.path.is_dir() && new.path.is_dir());
}

/// What a person or an agent can change while a pass runs.
struct Meanwhile {
    settings: Mutex<CleanupSettings>,
    stopping: AtomicBool,
}

type Change = fn(&Case, &Folder, &Meanwhile);

/// The pass has found that nothing keeps the folder. Then something changes: before its removal is
/// judged again, or after that, when only the last check is left. Git is not started either way.
#[test]
fn what_changes_during_the_pass_stops_the_next_removal() {
    let Some(case) = case().and_then(Case::where_programs_are_told) else {
        return;
    };
    // The counts of the pass when the change comes early, and when it comes late. None of them: the
    // core stops, and the pass has no result.
    let changes: [(&str, [Option<&str>; 2], Change); 8] = [
        ("mode", [Some("removable"); 2], |_, _, meanwhile| {
            meanwhile.settings.lock().unwrap().mode = CleanupMode::Suggest;
        }),
        ("days", [Some("waiting"); 2], |_, _, meanwhile| {
            meanwhile.settings.lock().unwrap().days = 90;
        }),
        ("pin", [Some("pinned"); 2], |case, folder, _| {
            case.pin(folder, true);
        }),
        ("stop", [None; 2], |_, _, meanwhile| {
            meanwhile.stopping.store(true, Ordering::SeqCst);
        }),
        ("env", [Some("ignored_files"); 2], |_, folder, _| {
            write(&folder.path.join(".env"), "KEY=mine\n")
        }),
        ("branch", [Some("not_checked"); 2], |case, folder, _| {
            case.f.git(&folder.path, &["switch", "-c", &folder.id]);
        }),
        (
            "reopened",
            [Some("task_open"), Some("not_checked")],
            |case, folder, _| {
                case.sql(
                    "UPDATE tasks SET state = 'open', closed_at = NULL WHERE worktree_id = ?1",
                    [&folder.id],
                );
            },
        ),
        (
            "closed-again",
            [Some("not_checked"); 2],
            |case, folder, _| {
                case.sql(
                    "UPDATE tasks SET closed_at = ?2 WHERE worktree_id = ?1",
                    params![folder.id, now()],
                );
            },
        ),
    ];
    for (name, expected, change) in &changes {
        for (expected, late) in expected.iter().zip([false, true]) {
            let folder = case.finished(&format!("{name}-{late}"));
            // Git would leave a mark if it were started.
            case.git_does("true", 0);
            let meanwhile = Meanwhile {
                settings: Mutex::new(AUTOMATIC),
                stopping: AtomicBool::new(false),
            };
            let asked = AtomicUsize::new(0);
            let settings = || {
                // The first question is before the look at the folder, the second before its removal.
                if asked.fetch_add(1, Ordering::SeqCst) == 1 && !late {
                    change(&case, &folder, &meanwhile);
                }
                *meanwhile.settings.lock().unwrap()
            };
            let publish = |event: SubscriptionData| {
                if late
                    && matches!(&event, SubscriptionData::WorktreeUpdated { worktree }
                        if worktree.state == State::Removing)
                {
                    change(&case, &folder, &meanwhile);
                }
            };
            let mut context = case.context();
            context.publish = &publish;
            let stored = case.stored_pass();
            let pass = case
                .try_pass(&context, &settings, &|| {
                    meanwhile.stopping.load(Ordering::SeqCst)
                })
                .unwrap();
            let step = format!("{name}, late: {late}");
            assert!(!case.started().exists(), "{step}: Git was started");
            assert!(folder.path.join("package.json").is_file(), "{step}");
            let row = case.row(&folder).unwrap();
            assert_eq!((row.state, row.failure), (State::Ready, None), "{step}");
            // Nothing was deleted, so it is no failed removal.
            assert!(
                case.log(None, None)
                    .entries
                    .iter()
                    .all(|entry| { entry.outcome == RemovalOutcome::Removed })
            );
            match (*expected, pass) {
                (None, None) => assert_eq!(case.stored_pass(), stored, "{step}"),
                (Some("removable"), Some(pass)) => {
                    assert_eq!((pass.removable, pass.kept), (1, counts(&[])), "{step}");
                }
                (Some(reason), Some(pass)) => {
                    let counted = (pass.removable, pass.kept);
                    assert_eq!(counted, (0, counts(&[(reason, 1)])), "{step}");
                }
                (expected, pass) => panic!("{step}: {expected:?}, {pass:?}"),
            }

            // The mode and the days hold only the pass: a person still removes the folder.
            case.git_as_always();
            case.pin(&folder, false);
            let _ = fs::remove_file(folder.path.join(".env"));
            case.sql(
                "UPDATE tasks SET state = 'closed', closed_at = 1 WHERE worktree_id = ?1",
                [&folder.id],
            );
            case.refresh();
            case.goes(&folder);
        }
    }
}

/// An agent started in the folder is seen by the removal's own look, since its start commits the
/// terminal in the same queue.
#[test]
fn an_agent_started_during_the_pass_keeps_its_folder() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.finished("next");
    let asked = AtomicUsize::new(0);
    let settings = || {
        if asked.fetch_add(1, Ordering::SeqCst) == 1 {
            case.tab(&folder, true);
        }
        AUTOMATIC
    };
    let pass = case
        .try_pass(&case.context(), &settings, &|| false)
        .unwrap()
        .unwrap();
    assert_eq!((pass.removed, pass.kept), (0, counts(&[("in_use", 1)])));
    assert!(folder.path.join("tracked.txt").is_file());
}

/// One folder that fails does not stop the others. It is tried again a day later.
#[test]
fn a_failed_removal_leaves_the_others_and_its_folder_a_day() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folders = ["a", "fails", "z"].map(|name| case.finished(name));
    // Told to remove this one, Git ends without having done it.
    case.git_after("case \"$*\" in\n*'worktree remove'*'/fails')\n  exit 0;;\nesac");
    let pass = case.pass(AUTOMATIC);
    assert_eq!(pass.removed, 2);
    assert_eq!(pass.kept, counts(&[("removal_failed", 1)]));
    assert_eq!(
        folders.each_ref().map(|folder| folder.path.exists()),
        [false, true, false]
    );
    case.git_as_always();

    let pass = case.pass(AUTOMATIC);
    assert_eq!(
        (pass.removed, pass.kept),
        (0, counts(&[("removal_failed", 1)]))
    );
    case.sql(
        "UPDATE operations SET finished_at = ?1 WHERE state = 'failed'",
        [now() - DAY],
    );
    assert_eq!(case.pass(AUTOMATIC).removed, 1);
    assert!(!folders[1].path.exists());
    assert!(case.branch("fails").is_some());
}

/// It had been decided already, so the pass does not wait for its days again.
#[test]
fn the_pass_ends_a_removal_that_was_cut_off() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.folder("cut-off");
    case.closes(&folder, now());
    case.cut_off(&folder, &[]);
    fs::remove_file(folder.path.join("tracked.txt")).unwrap();
    let pass = case.pass(CleanupSettings::default());
    assert_eq!((pass.removed, pass.removable), (0, 1));
    let pass = case.pass(AUTOMATIC);
    assert_eq!((pass.removed, pass.kept), (1, counts(&[])));
    assert!(!folder.path.exists());
    assert!(case.branch("cut-off").is_some());
}

/// The project's disk is away. Its rows say what was there before, so nothing goes by them.
#[test]
fn a_project_that_cannot_be_read_gets_no_pass() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folder = case.finished("finished");
    let away = case.f.root.path().join("away");
    fs::rename(&case.f.repo, &away).unwrap();
    let settings = || AUTOMATIC;
    let failure = case
        .try_pass(&case.context(), &settings, &|| false)
        .unwrap_err();
    assert_eq!(failure.code, "not_found");
    assert_eq!(case.stored_pass(), None);
    assert!(folder.path.join("tracked.txt").is_file());
    fs::rename(&away, &case.f.repo).unwrap();
    assert_eq!(case.pass(AUTOMATIC).removed, 1);
}

/// Somebody who waits for the repository gets it between two folders.
#[test]
fn the_pass_lets_others_in_between_two_folders() {
    let Some(case) = Case::new() else {
        return;
    };
    for name in ["one", "two", "three"] {
        case.finished(name);
    }
    let free = AtomicUsize::new(0);
    let stopping = || {
        let turns = case.f.queue.queued(&case.project.common_dir);
        free.fetch_add(usize::from(turns == 0), Ordering::SeqCst);
        false
    };
    let settings = CleanupSettings::default;
    case.try_pass(&case.context(), &settings, &stopping)
        .unwrap();
    // Before each folder and at the end.
    assert_eq!(free.into_inner(), 4);
}

/// Told to stop before the second folder, the pass looks at no more and has no result.
#[test]
fn the_pass_ends_with_the_core() {
    let Some(case) = Case::new().and_then(Case::where_programs_are_told) else {
        return;
    };
    let folders = ["one", "two"].map(|name| case.finished(name));
    let settings = || AUTOMATIC;
    let stopping = || !folders.iter().all(|folder| folder.path.exists());
    let pass = case
        .try_pass(&case.context(), &settings, &stopping)
        .unwrap();
    assert_eq!(pass, None);
    assert_eq!(case.stored_pass(), None);
    let left = folders.iter().filter(|folder| folder.path.exists());
    assert_eq!(left.count(), 1);
}

/// Everywhere but on Linux today: a program can work in the folder and nobody sees it, so the pass
/// removes nothing there, whatever the mode is.
#[test]
fn where_the_system_cannot_tell_the_programs_the_pass_removes_nothing() {
    let Some(mut case) = Case::new() else {
        return;
    };
    let folder = case.finished("unknown");
    let native = case.f.runner.platform.clone();
    let platform = Platform {
        processes: Arc::new(Untold(native.processes.clone())),
        pty: native.pty.clone(),
        ipc: native.ipc.clone(),
        lifetime: native.lifetime.clone(),
        paths: native.paths.clone(),
        machine_load: native.machine_load.clone(),
        network: native.network.clone(),
        shells: native.shells.clone(),
        secrets: native.secrets.clone(),
        sandbox: native.sandbox.clone(),
        desktop: native.desktop.clone(),
        trace: native.trace.clone(),
    };
    case.f.runner = GitRunner::new(Arc::new(platform), Arc::new(Mutex::new(UnitKind::Unknown)));
    case.f.use_git(case.f.git.clone());
    let program = Program::start(&folder.path);
    let before = files(&folder);
    for days in [3, 0] {
        let pass = case.pass(CleanupSettings { days, ..AUTOMATIC });
        assert_eq!((pass.removed, pass.removable), (0, 0));
        assert_eq!(pass.kept, counts(&[("not_checked", 1)]));
        // It acted as if it only suggested, and says so.
        assert_eq!(pass.mode, CleanupMode::Suggest);
    }
    assert_eq!(files(&folder), before);
    assert_eq!(case.branch("unknown"), Some(case.head(&case.f.repo)));
    assert!(case.log(None, None).entries.is_empty());
    drop(program);
    case.goes(&folder);
}

/// Red proof only. Each of these wants its case to fail while one check is switched off.
mod red {
    fn proof(off: &'static str, case: fn()) {
        use std::io::Write;
        super::super::super::super::super::cleanup::OFF.set(off);
        let red = std::panic::catch_unwind(case);
        super::super::super::super::super::cleanup::OFF.set("");
        let said = red.err().map(|said| {
            said.downcast_ref::<String>()
                .cloned()
                .or_else(|| said.downcast_ref::<&str>().map(|said| (*said).to_owned()))
        });
        let line = format!("RED-PROOF {off}: {said:?}\n");
        std::io::stderr().write_all(line.as_bytes()).unwrap();
        assert!(said.is_some(), "still green without {off}");
    }

    #[test]
    fn pinned_1() {
        proof("Pinned", super::every_reason_keeps_its_folder_from_the_pass);
    }

    #[test]
    fn external_2() {
        proof(
            "External",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn busy_3() {
        proof("Busy", super::every_reason_keeps_its_folder_from_the_pass);
    }

    #[test]
    fn missing_4() {
        proof(
            "Missing",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn in_use_5() {
        proof("InUse", super::every_reason_keeps_its_folder_from_the_pass);
    }

    #[test]
    fn may_be_in_use_6() {
        proof(
            "MayBeInUse",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn outside_program_7() {
        proof(
            "OutsideProgram",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn will_resume_8() {
        proof(
            "WillResume",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn task_open_9() {
        proof(
            "TaskOpen",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn run_folder_10() {
        proof(
            "RunFolder",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn locked_11() {
        proof("Locked", super::every_reason_keeps_its_folder_from_the_pass);
    }

    #[test]
    fn submodules_12() {
        proof(
            "Submodules",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn uncommitted_13() {
        proof(
            "Uncommitted",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn changed_since_close_14() {
        proof(
            "ChangedSinceClose",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn not_in_main_15() {
        proof(
            "NotInMain",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn pushed_only_16() {
        proof(
            "PushedOnly",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn ignored_files_17() {
        proof(
            "IgnoredFiles",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn not_by_ade_18() {
        proof(
            "NotByAde",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn no_closed_task_19() {
        proof(
            "NoClosedTask",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn removal_failed_20() {
        proof(
            "RemovalFailed",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn waiting_21() {
        proof(
            "Waiting",
            super::every_reason_keeps_its_folder_from_the_pass,
        );
    }

    #[test]
    fn mode_22() {
        proof(
            "Mode",
            super::what_changes_during_the_pass_stops_the_next_removal,
        );
    }

    #[test]
    fn late_mode_23() {
        proof(
            "LateMode",
            super::what_changes_during_the_pass_stops_the_next_removal,
        );
    }

    #[test]
    fn late_days_24() {
        proof(
            "LateDays",
            super::what_changes_during_the_pass_stops_the_next_removal,
        );
    }

    #[test]
    fn late_pin_25() {
        proof(
            "LatePin",
            super::what_changes_during_the_pass_stops_the_next_removal,
        );
    }

    #[test]
    fn late_stop_26() {
        proof(
            "LateStop",
            super::what_changes_during_the_pass_stops_the_next_removal,
        );
    }

    #[test]
    fn late_record_27() {
        proof(
            "LateRecord",
            super::what_changes_during_the_pass_stops_the_next_removal,
        );
    }

    #[test]
    fn late_branch_28() {
        proof(
            "LateBranch",
            super::what_changes_during_the_pass_stops_the_next_removal,
        );
    }

    #[test]
    fn programs_untold_29() {
        proof(
            "ProgramsUntold",
            super::where_the_system_cannot_tell_the_programs_the_pass_removes_nothing,
        );
    }

    #[test]
    fn recorded_now_30() {
        proof(
            "RecordedNow",
            super::a_folder_without_a_record_is_only_recorded_by_the_pass_that_finds_it,
        );
    }

    #[test]
    fn mode_off_31() {
        proof("ModeOff", super::the_mode_says_what_a_pass_does);
    }

    #[test]
    fn cut_off_32() {
        proof("CutOff", super::the_pass_ends_a_removal_that_was_cut_off);
    }

    #[test]
    fn removal_failed_33() {
        proof(
            "RemovalFailed",
            super::a_failed_removal_leaves_the_others_and_its_folder_a_day,
        );
    }

    #[test]
    fn reconcile_34() {
        proof(
            "Reconcile",
            super::a_project_that_cannot_be_read_gets_no_pass,
        );
    }

    #[test]
    fn stop_between_35() {
        proof("StopBetween", super::the_pass_ends_with_the_core);
    }
}
