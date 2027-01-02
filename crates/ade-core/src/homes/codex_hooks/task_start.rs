//! Proof of the current ADE SessionStart definition before a Codex task is sent.

use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

use ade_platform::{LaunchSpec, Platform};
use uuid::Uuid;

use super::*;

pub(crate) enum Proof {
    Current,
    Different { answered: Option<Vec<String>> },
    NoAnswer,
}

#[derive(Default)]
pub(crate) struct Cache {
    hashes: Mutex<HashMap<PathBuf, CachedHash>>,
    #[cfg(test)]
    unstamped: std::sync::atomic::AtomicBool,
}

pub(crate) struct Target<'a> {
    pub program: &'a Path,
    pub home: &'a Path,
    pub scoped: bool,
    pub revision: &'a str,
}

#[derive(PartialEq, Eq)]
struct ProgramMark {
    path: PathBuf,
    identity: Option<ade_platform::FileIdentity>,
    length: u64,
    changed: SystemTime,
}

struct CachedHash {
    mark: ProgramMark,
    revision: String,
    hash: String,
}

impl ProgramMark {
    fn read(platform: &Platform, program: &Path, data: &Path) -> Option<Self> {
        if !program.is_absolute() {
            return None;
        }
        let spec = LaunchSpec {
            program: program.to_owned(),
            args: Vec::new(),
            cwd: data.to_owned(),
            env: platform.shells.base_environment(false).ok()?.env,
            tag: "codex-hook-proof".into(),
            sandbox: None,
        };
        let launch = crate::clients::start::expand(platform, &spec).ok()?;
        let binary = &launch.program;
        // An unresolved shell shim (or an interpreter and script) does not identify the binary
        // that answered. Use a fresh proof there, never the shim's unchanged file stamp.
        if !launch.args.is_empty()
            || (ade_platform::host_os() == ade_platform::HostOs::Windows
                && binary.extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")
                }))
        {
            return None;
        }
        let metadata = fs::metadata(binary).ok()?;
        Some(Self {
            path: binary.clone(),
            identity: ade_platform::file_identity(binary),
            length: metadata.len(),
            changed: metadata.modified().ok()?,
        })
    }
}

impl Cache {
    #[cfg(test)]
    pub(crate) fn test_force_unstamped(&self) {
        self.unstamped
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    fn program_mark(
        &self,
        platform: &Platform,
        program: &Path,
        data: &Path,
    ) -> Option<ProgramMark> {
        #[cfg(test)]
        if self.unstamped.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        ProgramMark::read(platform, program, data)
    }

    pub(crate) fn current(
        &self,
        platform: &Platform,
        target: Target<'_>,
        timeout: Duration,
        last_answered: Option<&[String]>,
    ) -> Proof {
        let files = StdFs::new(platform.paths.clone());
        let Ok(data) = files.canonicalize(&platform.paths.dirs().data) else {
            return Proof::NoAnswer;
        };
        let document = ade_document(&data);
        let Some(before) = saved_approvals(&files, target.home, &document, target.scoped) else {
            return Proof::Different { answered: None };
        };
        let mark = self.program_mark(platform, target.program, &data);
        // An unstamped shim has no reusable definition hash. Remember only a mismatch that
        // Codex answered for this list and revision, so silence never suppresses another probe.
        if mark.is_none() && last_answered == Some(before.as_slice()) {
            return Proof::Different {
                answered: Some(before),
            };
        }
        let unstamped = mark.is_none();
        let Some(expected) =
            self.definition_hash(platform, &target, &data, &document, mark, timeout)
        else {
            return Proof::NoAnswer;
        };
        match saved_approvals(&files, target.home, &document, target.scoped) {
            Some(after) if after.contains(&expected) => Proof::Current,
            _ => Proof::Different {
                answered: unstamped.then_some(before),
            },
        }
    }

    fn definition_hash(
        &self,
        platform: &Platform,
        target: &Target<'_>,
        data: &Path,
        document: &Value,
        mark: Option<ProgramMark>,
        timeout: Duration,
    ) -> Option<String> {
        let program = target.program;
        if let Some(expected) = self
            .hashes
            .lock()
            .expect("Codex proof cache poisoned")
            .get(program)
            .filter(|entry| Some(&entry.mark) == mark.as_ref() && entry.revision == target.revision)
            .map(|entry| entry.hash.clone())
        {
            return Some(expected);
        }
        let started = Instant::now();
        let expected = read_definition_hash(platform, program, data, document, timeout);
        tracing::info!(
            os = std::env::consts::OS,
            duration_ms = started.elapsed().as_millis() as u64,
            answered = expected.is_some(),
            "Codex hook proof"
        );
        let expected = expected?;
        if let Some(mark) = mark {
            if self.program_mark(platform, program, data).as_ref() != Some(&mark) {
                return None;
            }
            self.hashes
                .lock()
                .expect("Codex proof cache poisoned")
                .insert(
                    program.to_owned(),
                    CachedHash {
                        mark,
                        revision: target.revision.into(),
                        hash: expected.clone(),
                    },
                );
        }
        Some(expected)
    }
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
    let (event, _, label) = EVENTS[0];
    let file_hash = KeptHooks::read(files, &home).ok().and_then(|hooks| {
        let document = hooks.document().ok()?;
        let groups = document["hooks"][event].as_array()?;
        let index = installed_group(groups, std::slice::from_ref(definitions), event)?;
        file_approval(files, &hooks.path, &config, label, index).map(str::to_owned)
    });
    let scoped_hash = scoped
        .then(|| scoped_key(label))
        .and_then(|key| enabled_approval(&config, &key).map(str::to_owned));
    let hashes: Vec<_> = file_hash.into_iter().chain(scoped_hash).collect();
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
