//! S11-d, option B: the locally provisioned runtime (homes.md 4.3), with a fake Python.

mod support;

use std::{fs, time::Duration};

use ade_memory::bundled::{
    self, BUNDLED_VERSION, LOCK, ProvisionError, UPSTREAM_INDEX, provision, ready_runtime,
};
use support::{FAKE_PY, Machine, write_script};

const BOUND: Duration = Duration::from_secs(30);

fn calls(record: &std::path::Path) -> Vec<(Vec<String>, Vec<String>)> {
    let text = fs::read_to_string(record).unwrap_or_default();
    let (mut all, mut args, mut env) = (Vec::new(), Vec::new(), Vec::new());
    for line in text.lines() {
        if let Some(arg) = line.strip_prefix("arg: ") {
            args.push(arg.to_owned());
        } else if let Some(var) = line.strip_prefix("env: ") {
            env.push(var.to_owned());
        } else if line == "end" {
            all.push((std::mem::take(&mut args), std::mem::take(&mut env)));
        }
    }
    all
}

#[test]
fn provisioning_installs_the_pinned_lock_from_upstream_with_hashes_and_no_model() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(None);
    let python = machine.root.path().join("fake").join("python3");
    write_script(&python, FAKE_PY);
    let record = machine.root.path().join("py-record.txt");
    let mut env = machine.env();
    env.insert("FAKE_PY_RECORD".into(), record.as_os_str().to_owned());
    // Settings that could send the install elsewhere must not reach it.
    env.insert(
        "PIP_INDEX_URL".into(),
        "http://mirror.invalid/simple".into(),
    );
    env.insert(
        "PIP_EXTRA_INDEX_URL".into(),
        "http://mirror.invalid/simple".into(),
    );
    env.insert("PYTHONPATH".into(), "/elsewhere".into());

    let marker = provision(&machine.data, &python, &env, BOUND).unwrap();
    assert_eq!(marker.version, BUNDLED_VERSION);
    assert_eq!(ready_runtime(&machine.data), Some(marker));

    let all = calls(&record);
    let steps: Vec<String> = all.iter().map(|(args, _)| args.join(" ")).collect();
    assert_eq!(all.len(), 3, "version check, venv, install: {steps:?}");
    assert!(steps[0].contains("sys.version_info"));
    let root = bundled::runtime_root(&machine.data);
    assert_eq!(steps[1], format!("-m venv {}", root.join("venv").display()));
    let lock = root.join("requirements.lock");
    assert_eq!(
        steps[2],
        format!(
            "-m pip install --require-hashes --no-deps --only-binary=:all: --index-url {UPSTREAM_INDEX} \
             --disable-pip-version-check --no-input -r {}",
            lock.display()
        )
    );
    // No model step, no `uv`, `uvx` or Homebrew, and no inherited index or path setting.
    assert!(steps.iter().all(|step| !step.contains("TextEmbedding")));
    assert!(
        steps
            .iter()
            .all(|step| !step.contains("uvx") && !step.contains("brew"))
    );
    for (_, vars) in &all {
        assert!(
            vars.iter()
                .all(|v| !v.starts_with("PIP_INDEX_URL") && !v.starts_with("PIP_EXTRA"))
        );
        assert!(vars.iter().all(|v| !v.starts_with("PYTHONPATH")));
        assert!(vars.iter().all(|v| !v.starts_with("BASIC_MEMORY_")));
        assert!(vars.contains(&"PYTHONNOUSERSITE=1".to_owned()));
    }
    assert_eq!(fs::read_to_string(&lock).unwrap(), LOCK);
    assert!(
        !bundled::fastembed_cache(&machine.data).exists(),
        "no model fetched"
    );

    // A finished runtime is returned as it is: nothing runs again.
    provision(&machine.data, &python, &env, BOUND).unwrap();
    assert_eq!(calls(&record).len(), 3);
}

#[test]
fn a_python_older_than_3_12_creates_nothing() {
    if !support::posix() {
        return;
    }
    let machine = Machine::new(None);
    let python = machine.root.path().join("fake").join("python3");
    write_script(&python, FAKE_PY);
    let mut env = machine.env();
    env.insert("FAKE_PY_OLD".into(), "1".into());
    let error = provision(&machine.data, &python, &env, BOUND).unwrap_err();
    assert!(matches!(error, ProvisionError::PythonTooOld));
    assert!(!bundled::runtime_root(&machine.data).exists());
    assert!(ready_runtime(&machine.data).is_none());
}
