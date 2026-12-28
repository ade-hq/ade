//! Disposable launch trace for the same-account recovery fixture.

use std::{
    fmt::Arguments,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{accounts::gate::Gates, store::AccountRecord, supervisor::now};

struct Scene {
    root: PathBuf,
    accounts: [(String, PathBuf); 2],
}

static SCENE: OnceLock<Scene> = OnceLock::new();
static SEQUENCE: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn arm(root: &Path, accounts: [(&str, &Path); 2]) {
    let _ = SCENE.set(Scene {
        root: root.to_owned(),
        accounts: accounts.map(|(id, home)| (id.to_owned(), home.to_owned())),
    });
}

pub(crate) fn fixture(root: &Path) -> bool {
    SCENE.get().is_some_and(|scene| scene.root == root)
}

pub(crate) fn account(id: &str) -> bool {
    SCENE
        .get()
        .is_some_and(|scene| scene.accounts.iter().any(|(known, _)| known == id))
}

pub(crate) fn vendor_account(home: &Path) -> Option<&'static str> {
    SCENE
        .get()?
        .accounts
        .iter()
        .find_map(|(id, known)| (known == home).then_some(id.as_str()))
}

pub(crate) fn gate(gates: Gates) -> &'static str {
    match gates {
        Gates::Skipped => "Skipped",
        Gates::Strict => "Strict",
        Gates::StrictHandover => "StrictHandover",
        Gates::StrictRestore => "StrictRestore",
        Gates::Asked => "Asked",
        Gates::AskedOnOwn => "AskedOnOwn",
        Gates::Pressed => "Pressed",
        Gates::PressedWithoutUnknown => "PressedWithoutUnknown",
        Gates::PressedWithUnknown => "PressedWithUnknown",
        Gates::PressedByPlan => "PressedByPlan",
        Gates::PressedWithoutFull => "PressedWithoutFull",
        Gates::PressedAtFull(_) => "PressedAtFull",
        Gates::PressedAtUnknown(_) => "PressedAtUnknown",
    }
}

pub(crate) fn event(stage: &str, fields: Arguments<'_>) {
    let mut out = io::stderr().lock();
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let _ = writeln!(out, "ADE-1108 seq={sequence} at={} {stage} {fields}", now());
}

pub(crate) fn reading(stage: &str, row: &AccountRecord, fields: Arguments<'_>) {
    if !account(&row.account.id) {
        return;
    }
    let reading = row.account.limits.as_ref();
    let sample = reading.map(|reading| {
        (
            &reading.source,
            &reading.read_at,
            reading.verdict,
            reading.incomplete,
        )
    });
    let windows: Vec<_> = reading
        .into_iter()
        .flat_map(|reading| &reading.windows)
        .map(|window| (&window.used_percent, &window.resets_at, window.reached))
        .collect();
    event(
        stage,
        format_args!(
            "account={} sample(source,time,verdict,incomplete)={sample:?} windows(used,reset,reached)={windows:?} failure={:?} {fields}",
            row.account.id, row.limit_failure
        ),
    );
}
