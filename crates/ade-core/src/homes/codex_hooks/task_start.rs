//! Proof of the current ADE SessionStart definition before a Codex task is sent.

use std::{fs, path::PathBuf, time::Duration};

use ade_platform::{LaunchSpec, Platform};
use uuid::Uuid;

use super::*;

pub(crate) fn current(
    platform: &Platform,
    program: &Path,
    home: &Path,
    scoped: bool,
    timeout: Duration,
) -> Option<Vec<String>> {
    let files = StdFs::new(platform.paths.clone());
    let data = files.canonicalize(&platform.paths.dirs().data).ok()?;
    let document = ade_document(&data);
    let before = saved_approvals(&files, home, &document, scoped)?;
    let expected = read_definition_hash(platform, program, &data, &document, timeout)?;
    (before.iter().any(|hash| hash == &expected)
        && saved_approvals(&files, home, &document, scoped).is_some_and(|after| after == before))
    .then_some(before)
}

pub(crate) fn observed(platform: &Platform, home: &Path, scoped: bool) -> Option<Vec<String>> {
    let files = StdFs::new(platform.paths.clone());
    let data = files.canonicalize(&platform.paths.dirs().data).ok()?;
    saved_approvals(&files, home, &ade_document(&data), scoped)
}

pub(crate) fn revision(platform: &Platform) -> Option<String> {
    let data = platform
        .paths
        .canonicalize(&platform.paths.dirs().data)
        .ok()?;
    let definitions = serde_json::to_vec(&ade_document(data.as_path())).ok()?;
    Some(sha256_hex(&definitions))
}

fn saved_approvals(
    files: &dyn HomeFs,
    home: &Path,
    definitions: &Value,
    scoped: bool,
) -> Option<Vec<String>> {
    let home = files.canonicalize(home).ok()?;
    // This is the same bounded config.toml read used for the Dialogue setup state. File-backed
    // approval also needs the exact ADE group at the index that its saved key names.
    let config = read_config(files, &home)?;
    let file_key = KeptHooks::read(files, &home).ok().and_then(|hooks| {
        installed_key(&hooks.path, &hooks.document().ok()?, definitions, EVENTS[0])
    });
    let hashes: Vec<_> = file_key
        .into_iter()
        .chain(scoped.then(|| scoped_key(EVENTS[0].2)))
        .filter_map(|key| enabled_approval(&config, &key).map(str::to_owned))
        .collect();
    (!hashes.is_empty()).then_some(hashes)
}

fn read_definition_hash(
    platform: &Platform,
    program: &Path,
    data: &Path,
    document: &Value,
    timeout: Duration,
) -> Option<String> {
    // Codex normalizes the same handler identically from hooks.json and SessionFlags. Let the
    // given executable compute the hash so that a new Codex rule cannot make stale trust match.
    // No user configuration, plugins, auth or project directory enters the probe home.
    let home = platform
        .paths
        .dirs()
        .runtime
        .join(format!("codex-hook-probe-{}", Uuid::now_v7()));
    platform.paths.ensure_private_dir(&home).ok()?;
    let _cleanup = ProbeHome(home.clone());
    let home = platform.paths.canonicalize(&home).ok()?;
    let home = home.as_path();
    fs::write(home.join("hooks.json"), serde_json::to_vec(document).ok()?).ok()?;
    let mut env = platform.shells.base_environment(false).ok()?.env;
    env.set("CODEX_HOME", home);
    let probe = LaunchSpec {
        program: program.to_owned(),
        args: Vec::new(),
        cwd: home.to_owned(),
        env,
        tag: "codex-hook-proof".into(),
        sandbox: None,
    };
    let listed = crate::accounts::codex::list_hooks_in_probe_home(platform, probe, timeout)?;
    let records = expected(home, data);
    let session_start = records.first()?;
    let mut found = listed
        .iter()
        .filter(|record| record.key == session_start.key);
    let first = found.next()?;
    (found.next().is_none() && matches(first, session_start)).then(|| first.current_hash.clone())
}

struct ProbeHome(PathBuf);

impl Drop for ProbeHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
