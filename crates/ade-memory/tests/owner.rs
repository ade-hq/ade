//! S11-d, option A: his installation, the consent plan and `project add` (homes.md 4.2), against a
//! fake `basic-memory` program and fake folders. The real Basic Memory is never started.

mod support;

use std::{collections::BTreeMap, fs};

use ade_memory::{
    config::ProjectMode,
    detect::{BundledReason, Installation, OwnerOption, Version, choose, detect},
    owner::{Consent, EnableError, PlanError, enable, plan},
};
use support::{Machine, hashes, snapshot};

fn folder(machine: &Machine) -> std::path::PathBuf {
    machine.data.join("memory").join("p1").join("notes")
}

fn expected_env(machine: &Machine) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("BASIC_MEMORY_AUTO_UPDATE".to_owned(), "false".to_owned()),
        (
            "BASIC_MEMORY_CONFIG_DIR".to_owned(),
            machine.config.to_string_lossy().into_owned(),
        ),
    ])
}

/// A symbolic link made by the system's own `ln`, so the test stays free of OS-specific code.
fn link(target: &std::path::Path, at: &std::path::Path) {
    let made = std::process::Command::new("ln")
        .arg("-s")
        .arg(target)
        .arg(at)
        .status()
        .unwrap();
    assert!(made.success());
}

/// True when the folder really refuses a write from this process (it does not for root).
fn lock_holds(machine: &Machine) -> bool {
    let probe = machine.config.join("probe");
    match fs::write(&probe, b"x") {
        Ok(()) => {
            let _ = fs::remove_file(probe);
            false
        }
        Err(_) => true,
    }
}

#[test]
fn turning_memory_on_runs_project_add_once_without_a_terminal() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&["main", "work"], None);
    machine.lock_config();
    let before = snapshot(&machine.config);
    let env = machine.env();

    let found = detect(&env, &machine.home).unwrap();
    assert_eq!(found.version, Version::Known("1.1.0".into()));
    assert_eq!(found.config_dir, machine.config);
    let summary = found.config.as_ref().unwrap();
    assert_eq!(summary.projects.len(), 2);
    assert_eq!(summary.projects["main"], ProjectMode::Local);
    assert_eq!(choose(Some(&found), OwnerOption::Mine), Installation::Owner);

    // The dialog's plan: nothing has run and nothing has changed.
    let notes = folder(&machine);
    let shown = plan(&found, "shop", &notes).unwrap();
    assert!(machine.invocations().is_empty());
    assert_eq!(snapshot(&machine.config), before);

    let done = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap();
    assert_eq!(done.runs, 1);
    assert_eq!(done.name, "ade-shop");
    let runs = machine.invocations();
    assert_eq!(runs.len(), 1, "exactly one run");
    assert_eq!(
        runs[0].args,
        format!("project add ade-shop {} --local", notes.display())
    );
    assert!(!runs[0].stdin_tty && !runs[0].stdout_tty, "no terminal");
    // Only the two variables ADE sets: no inherited BASIC_MEMORY_* variable reaches the program.
    assert_eq!(runs[0].env, expected_env(&machine));
}

#[test]
fn ades_own_process_writes_nothing_in_his_config_folder() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&["main"], None);
    machine.lock_config();
    // The guard has to work first: a direct write by this user into the locked folder fails. If it
    // did not (the tests run as root), the rest of the test would prove nothing.
    assert!(
        lock_holds(&machine),
        "the permission guard does not stop a direct write by this user"
    );
    let before = hashes(&machine.config);
    let env = machine.env();
    let notes = folder(&machine);

    // Detection and the plan run against a folder that refuses every write.
    let found = detect(&env, &machine.home).unwrap();
    let shown = plan(&found, "shop", &notes).unwrap();
    assert_eq!(hashes(&machine.config), before);
    assert!(machine.written().is_empty(), "nothing wrote yet");

    // The command's own changes there are the vendor's and are allowed. The fake lists every path
    // it writes; each change in the folder, by content hash, has to be on that list. Anything else
    // (an ADE write) is a change the fake's log does not explain.
    enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap();
    let after = hashes(&machine.config);
    let written = machine.written();
    assert!(!written.is_empty());
    let changed: Vec<_> = after
        .iter()
        .filter(|(path, hash)| before.get(*path) != Some(*hash))
        .map(|(path, _)| path.clone())
        .chain(
            before
                .keys()
                .filter(|path| !after.contains_key(*path))
                .cloned(),
        )
        .collect();
    assert!(!changed.is_empty());
    for path in &changed {
        let is_folder_marker = path.to_string_lossy().ends_with('/');
        assert!(
            is_folder_marker || written.contains(path),
            "the fake's log does not explain a change to {}",
            path.display()
        );
    }
    // What was written is what was meant: the entry, the row and the log line, and none of his
    // other entries moved.
    let config = fs::read_to_string(machine.config.join("config.json")).unwrap();
    assert!(config.contains("ade-shop"));
    assert!(config.contains("main"));
    assert!(
        fs::read_to_string(machine.config.join("rows.txt"))
            .unwrap()
            .starts_with("ade-shop|")
    );
}

#[test]
fn a_config_with_project_root_makes_the_dialog_show_that_folder() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    let root = machine.data.join("bm-root");
    fs::create_dir_all(&root).unwrap();
    machine.seed_config(&[], Some(root.to_str().unwrap()));
    let mut env = machine.env();
    env.insert("FAKE_BM_PROJECT_ROOT".into(), root.as_os_str().to_owned());
    let notes = folder(&machine);
    let found = detect(&env, &machine.home).unwrap();
    let shown = plan(&found, "shop", &notes).unwrap();
    assert!(shown.project_root_applied);
    assert_eq!(shown.effective_folder, root.join("ade-shop"));
    assert_eq!(shown.requested_folder, notes);
    assert!(
        shown
            .command_line()
            .contains(&root.join("ade-shop").to_string_lossy().into_owned())
    );

    let done = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap();
    assert_eq!(done.folder, root.join("ade-shop"));
    let runs = machine.invocations();
    assert_eq!(
        runs[0].args,
        format!(
            "project add ade-shop {} --local",
            root.join("ade-shop").display()
        )
    );
    assert_eq!(
        runs[0].folder.as_deref(),
        Some(root.join("ade-shop").to_str().unwrap())
    );
    assert!(root.join("ade-shop").is_dir());
    assert!(!notes.exists(), "the folder he did not choose was not made");
}

#[test]
fn a_project_root_with_a_link_shows_the_folder_the_link_leads_to() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    let root = machine.data.join("bm-root");
    let real = root.join("real-place");
    fs::create_dir_all(&real).unwrap();
    // `<root>/ade-shop` already is a link to a sibling below the root: Basic Memory resolves it.
    link(&real, &root.join("ade-shop"));
    machine.seed_config(&[], Some(root.to_str().unwrap()));
    let mut env = machine.env();
    env.insert("FAKE_BM_PROJECT_ROOT".into(), root.as_os_str().to_owned());
    let notes = folder(&machine);
    let found = detect(&env, &machine.home).unwrap();
    let shown = plan(&found, "shop", &notes).unwrap();
    assert_eq!(shown.effective_folder, real.canonicalize().unwrap());
    let done = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap();
    assert_eq!(done.folder, real.canonicalize().unwrap());
    assert_eq!(
        machine.invocations()[0].folder.as_deref(),
        Some(real.canonicalize().unwrap().to_str().unwrap())
    );

    // A link that leaves the root: the plan is refused and nothing runs.
    let machine = Machine::new(Some("1.1.0"));
    let root = machine.data.join("bm-root");
    let outside = machine.data.join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    link(&outside, &root.join("ade-shop"));
    machine.seed_config(&[], Some(root.to_str().unwrap()));
    let found = detect(&machine.env(), &machine.home).unwrap();
    assert!(matches!(
        plan(&found, "shop", &notes),
        Err(PlanError::OutsideProjectRoot)
    ));
    assert!(machine.invocations().is_empty());
}

#[test]
fn a_database_row_without_a_config_entry_shows_the_rows_folder_and_is_adopted_there() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&["main"], None);
    let earlier = machine.data.join("earlier-notes");
    machine.seed_row("ade-shop", &earlier);
    let env = machine.env();
    let notes = folder(&machine);
    let found = detect(&env, &machine.home).unwrap();
    // The config has no `ade-shop`, so the name is free, but his database has the row.
    let shown = plan(&found, "shop", &notes).unwrap();
    assert_eq!(shown.name, "ade-shop");
    assert!(shown.adopts_existing_row);
    assert_eq!(shown.effective_folder, earlier);
    assert_eq!(shown.requested_folder, notes);
    let done = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap();
    assert_eq!(done.folder, earlier);
    assert!(!notes.exists(), "the folder ADE asked for was not made");
}

#[test]
fn a_registration_at_another_folder_than_the_approved_one_is_reported() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&[], None);
    let mut env = machine.env();
    env.insert("FAKE_BM_REGISTER_AS".into(), "/somewhere/else".into());
    let notes = folder(&machine);
    let found = detect(&env, &machine.home).unwrap();
    let shown = plan(&found, "shop", &notes).unwrap();
    let error = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap_err();
    match error {
        EnableError::PathMismatch {
            approved,
            registered,
        } => {
            assert_eq!(approved, notes);
            assert_eq!(registered, std::path::PathBuf::from("/somewhere/else"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_taken_name_gets_a_number() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&["ade-shop"], None);
    let env = machine.env();
    let notes = folder(&machine);
    let found = detect(&env, &machine.home).unwrap();
    let shown = plan(&found, "shop", &notes).unwrap();
    assert_eq!(shown.name, "ade-shop-2");
    let done = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap();
    assert_eq!(done.name, "ade-shop-2");
}

#[test]
fn a_config_that_lost_the_entry_runs_the_command_once_more_then_reports() {
    if !support::posix() {
        return;
    }
    // One run lost to another of his processes: the second run records it.
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&[], None);
    let mut env = machine.env();
    env.insert("FAKE_BM_DROP".into(), "1".into());
    let notes = folder(&machine);
    let found = detect(&env, &machine.home).unwrap();
    let shown = plan(&found, "shop", &notes).unwrap();
    let done = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap();
    assert_eq!(done.runs, 2);
    assert_eq!(machine.invocations().len(), 2);

    // The entry was lost and in the meantime his other process set a `project_root`: the retry
    // plans again, finds a plan the owner did not approve and does not run.
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&[], None);
    let mut env = machine.env();
    env.insert("FAKE_BM_DROP".into(), "1".into());
    env.insert("FAKE_BM_RIVAL".into(), "1".into());
    let found = detect(&env, &machine.home).unwrap();
    let shown = plan(&found, "shop", &notes).unwrap();
    let error = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap_err();
    assert!(matches!(error, EnableError::PlanChanged), "{error:?}");
    assert_eq!(
        machine.invocations().len(),
        1,
        "no second run without a new consent"
    );

    // Two lost runs: ADE reports and creates nothing else.
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&[], None);
    let mut env = machine.env();
    env.insert("FAKE_BM_DROP".into(), "2".into());
    let found = detect(&env, &machine.home).unwrap();
    let shown = plan(&found, "shop", &notes).unwrap();
    let error = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap_err();
    assert!(
        matches!(error, EnableError::NotRecorded { runs: 2 }),
        "{error:?}"
    );
    assert_eq!(machine.invocations().len(), 2, "never a third run");
}

#[test]
fn a_version_outside_the_list_creates_nothing_and_offers_option_b() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.2.0"));
    machine.seed_config(&["main"], None);
    let before = snapshot(&machine.config);
    let env = machine.env();
    let notes = folder(&machine);
    let found = detect(&env, &machine.home).unwrap();
    assert_eq!(
        choose(Some(&found), OwnerOption::Mine),
        Installation::Bundled(BundledReason::UnverifiedVersion("1.2.0".into()))
    );
    let shown = plan(&found, "shop", &notes).unwrap();
    let error = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        EnableError::NotUsable(Installation::Bundled(BundledReason::UnverifiedVersion(_)))
    ));
    assert!(
        machine.invocations().is_empty(),
        "his program was not started"
    );
    assert_eq!(snapshot(&machine.config), before);

    // No Basic Memory at all: option B as well.
    let machine = Machine::new(None);
    assert!(detect(&machine.env(), &machine.home).is_none());
    assert_eq!(
        choose(None, OwnerOption::Mine),
        Installation::Bundled(BundledReason::NoBasicMemory)
    );
}

#[test]
fn nothing_runs_without_the_consent_of_this_plan() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&[], None);
    let env = machine.env();
    let notes = folder(&machine);
    let found = detect(&env, &machine.home).unwrap();
    let shown = plan(&found, "shop", &notes).unwrap();
    let other = plan(&found, "other", &notes).unwrap();
    let error = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&other),
    )
    .unwrap_err();
    assert!(matches!(error, EnableError::NotConsented));
    assert!(machine.invocations().is_empty());

    // His setup changed after the dialog (a project of that name appeared): the dialog is shown again.
    machine.seed_config(&["ade-shop"], None);
    let error = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap_err();
    assert!(matches!(error, EnableError::PlanChanged));
    assert!(machine.invocations().is_empty());
}

#[test]
fn a_config_folder_with_non_ascii_letters_still_shows_the_rows_folder() {
    if !support::posix() {
        return;
    }
    let mut machine = Machine::new(Some("1.1.0"));
    machine.config = machine.home.join("Mémoire").join("日本語");
    machine.seed_config(&["main"], None);
    let earlier = machine.data.join("earlier-notes");
    machine.seed_row("ade-shop", &earlier);
    let mut env = machine.env();
    env.insert(
        "BASIC_MEMORY_CONFIG_DIR".into(),
        machine.config.as_os_str().to_owned(),
    );
    let notes = folder(&machine);
    let found = detect(&env, &machine.home).unwrap();
    assert_eq!(found.config_dir, machine.config);
    let shown = plan(&found, "shop", &notes).unwrap();
    assert!(shown.adopts_existing_row);
    assert_eq!(shown.effective_folder, earlier);
    let done = enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap();
    assert_eq!(done.folder, earlier);
}

#[test]
fn a_database_that_cannot_be_read_blocks_the_plan() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&["main"], None);
    let env = machine.env();
    let notes = folder(&machine);
    // A file that is not a database: the row it may hold decides the folder, so there is no plan.
    fs::write(
        machine.config.join("memory.db"),
        b"this is not a database file at all",
    )
    .unwrap();
    let found = detect(&env, &machine.home).unwrap();
    assert!(matches!(
        plan(&found, "shop", &notes),
        Err(PlanError::DatabaseUnreadable)
    ));
    // A database with no `project` table is unreadable for the same reason.
    fs::remove_file(machine.config.join("memory.db")).unwrap();
    let db = rusqlite::Connection::open(machine.config.join("memory.db")).unwrap();
    db.execute_batch("CREATE TABLE other (x TEXT)").unwrap();
    drop(db);
    assert!(matches!(
        plan(&found, "shop", &notes),
        Err(PlanError::DatabaseUnreadable)
    ));
    assert!(machine.invocations().is_empty());

    // No file at all, and an empty one, are no row.
    fs::remove_file(machine.config.join("memory.db")).unwrap();
    assert!(plan(&found, "shop", &notes).is_ok());
    fs::write(machine.config.join("memory.db"), b"").unwrap();
    assert!(plan(&found, "shop", &notes).is_ok());
}
