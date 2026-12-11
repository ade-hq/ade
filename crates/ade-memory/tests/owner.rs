//! S11-d, option A: his installation, the consent plan and `project add` (homes.md 4.2), against a
//! fake `basic-memory` program and fake folders. The real Basic Memory is never started.

mod support;

use std::{collections::BTreeMap, fs};

use ade_memory::{
    config::ProjectMode,
    detect::{BundledReason, Installation, OwnerOption, Version, choose, detect},
    owner::{Consent, EnableError, enable, plan},
};
use support::{Machine, snapshot};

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
    // As any user but root, the locked folder refuses a write: an ADE write would fail the test.
    let _refuses_writes = lock_holds(&machine);
    let before = snapshot(&machine.config);
    let env = machine.env();
    let notes = folder(&machine);

    // Detection and the plan run against a folder that refuses every write.
    let found = detect(&env, &machine.home).unwrap();
    let shown = plan(&found, "shop", &notes).unwrap();
    assert_eq!(snapshot(&machine.config), before);

    // The command's own changes there are the vendor's and are allowed: its config entry, its
    // database, its log (and the fake's two bookkeeping files). The check afterwards reads the
    // folder the fake locked again, so any ADE write would fail.
    enable(
        &env,
        &machine.home,
        "shop",
        &notes,
        &shown,
        &Consent::for_plan(&shown),
    )
    .unwrap();
    let after = snapshot(&machine.config);
    let allowed = [
        "config.json",
        "projects.txt",
        "memory.db",
        "basic-memory.log",
        "runs",
    ];
    for name in after.keys().filter(|name| !before.contains_key(*name)) {
        assert!(
            allowed.contains(&name.as_str()),
            "unexpected new file {name}"
        );
    }
    assert!(after["memory.db"].starts_with(b"row ade-shop"));
    let config = String::from_utf8(after["config.json"].clone()).unwrap();
    assert!(config.contains("ade-shop"));
}

#[test]
fn a_config_with_project_root_makes_the_dialog_show_that_folder() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(Some("1.1.0"));
    let root = machine.data.join("bm-root");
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
