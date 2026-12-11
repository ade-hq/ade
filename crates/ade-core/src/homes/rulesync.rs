//! ADE's own copy of Rulesync (1.11), pinned to one version with its registry integrity, and the
//! scratch run of 1.7 step 1. No network is used: `generate` reads a checkout and writes one
//! directory, and ADE passes it nothing else.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};

use ade_platform::{Environment, LaunchSpec, Platform};
use serde_json::Value;

use super::{
    Client, Feature, ProjectionError, Reason,
    fs::HomeFs,
    guard::Guard,
    hashing::sha256_hex,
    plan::{self, Plan},
};
use crate::accounts::probe::capture_vendor_output;

pub const PINNED_VERSION: &str = "46.0.0";
/// The npm registry integrity of the `rulesync@46.0.0` tarball, as `bun.lock` records it.
pub const PINNED_INTEGRITY: &str = "sha512-lHcbg2ERQzAiLMou/fDLCuOyK0iY7sHT2/FK+Zzt5EfvDRnGjV/nmVExLTWKnkxNmWH1ukMEANdFgwKN0N8sXg==";
pub const PINNED_LICENSE: &str = "MIT";
/// The digest of the files of the `rulesync@46.0.0` package that the integrity above names: the
/// SHA-256 of the sorted lines `path NUL SHA-256 of the file` of every file in the package folder.
/// It is taken from the install of that exact tarball, so a folder that is not those bytes is
/// never run. Changing the pin changes both values together.
pub const PINNED_TREE_DIGEST: &str =
    "d3933a49f17fdc256823420026b797e8b3545c918e0fd35dd4b86a35ab14af7a";
/// The package's executable entry, relative to the package folder.
pub const ENTRY: &str = "dist/cli/index.js";

const RUN_TIMEOUT: Duration = Duration::from_secs(120);
const OUTPUT_LIMIT: u64 = 8 * 1024 * 1024;
const MANIFEST_LIMIT: u64 = 1024 * 1024;
const PACKAGE_FILE_LIMIT: u64 = 64 * 1024 * 1024;

/// A `bun.lock` that pins this package: the version and the registry integrity, together on the
/// same entry. CI runs this against the repository's lock file.
pub fn lock_pins_package(lock: &str) -> bool {
    lock.lines().any(|line| {
        line.contains(&format!("\"rulesync@{PINNED_VERSION}\"")) && line.contains(PINNED_INTEGRITY)
    })
}

/// The Node runtime that S10's installer provides, and the installed package folder.
#[derive(Debug, Clone)]
pub struct Runtime {
    pub node: PathBuf,
    /// The folder of the installed `rulesync` package, `node_modules/rulesync`.
    pub package_dir: PathBuf,
    /// Set once the package files were hashed and matched the pin.
    verified: Arc<OnceLock<()>>,
    /// The digest the package must have; the pin unless a test names another (see
    /// `homes::provision`, whose tests build fake packages).
    tree_digest: Option<String>,
}

/// The digest of every file below `dir`, read through the guard under `dir`: a link, a special
/// file or an unreadable entry gives `None`.
pub fn package_digest(fs: &dyn HomeFs, dir: &Path) -> Option<String> {
    fn visit(
        guard: &Guard<'_>,
        fs: &dyn HomeFs,
        dir: &Path,
        prefix: &str,
        lines: &mut Vec<String>,
    ) -> Option<()> {
        for entry in fs.read_dir(dir).ok()? {
            let relative = format!("{prefix}{}", entry.text());
            let path = dir.join(&entry.name);
            let resolved = guard.admit(&path).ok()?;
            match entry.kind {
                super::fs::EntryKind::File => lines.push(format!(
                    "{relative}\0{}\n",
                    sha256_hex(&fs.read(&resolved, PACKAGE_FILE_LIMIT).ok()?)
                )),
                super::fs::EntryKind::Dir => {
                    visit(guard, fs, &resolved, &format!("{relative}/"), lines)?
                }
                _ => return None,
            }
        }
        Some(())
    }
    let guard = Guard::new(fs, dir);
    let mut lines = Vec::new();
    visit(&guard, fs, dir, "", &mut lines)?;
    lines.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    Some(sha256_hex(lines.concat().as_bytes()))
}

impl Runtime {
    pub fn new(node: PathBuf, package_dir: PathBuf) -> Self {
        Runtime {
            node,
            package_dir,
            verified: Arc::default(),
            tree_digest: None,
        }
    }

    /// The same runtime, checked against `digest` instead of [`PINNED_TREE_DIGEST`]. Only the
    /// provisioner uses it, with the digest its own pins carry (the pin itself in production).
    pub(super) fn with_tree_digest(mut self, digest: &str) -> Self {
        self.tree_digest = (digest != PINNED_TREE_DIGEST).then(|| digest.to_owned());
        self
    }

    /// The installed package is the pinned one: name, version and licence, and the entry exists.
    /// A copy ADE did not pin is never run.
    pub fn verify(&self, fs: &dyn HomeFs) -> Result<(), ProjectionError> {
        let fail = |what: &str| ProjectionError::new(Reason::Rulesync, what);
        let bytes = fs
            .read(&self.package_dir.join("package.json"), MANIFEST_LIMIT)
            .map_err(|_| fail("package.json"))?;
        let manifest: Value = serde_json::from_slice(&bytes).map_err(|_| fail("package.json"))?;
        let text = |name: &str| manifest.get(name).and_then(Value::as_str);
        if text("name") != Some("rulesync") {
            return Err(fail("the package is not rulesync"));
        }
        if text("version") != Some(PINNED_VERSION) {
            return Err(fail("the package is not the pinned version"));
        }
        if text("license") != Some(PINNED_LICENSE) {
            return Err(fail("the package licence is not the pinned one"));
        }
        match fs.metadata(&self.package_dir.join(ENTRY)) {
            Ok(meta) if meta.kind == super::fs::EntryKind::File => {}
            _ => return Err(fail("the package has no entry")),
        }
        // The name and version are the package's own claim. Its files must be the bytes of the
        // tarball the lock pins (checked once per runtime).
        if self.verified.get().is_none() {
            let expected = self.tree_digest.as_deref().unwrap_or(PINNED_TREE_DIGEST);
            if package_digest(fs, &self.package_dir).as_deref() != Some(expected) {
                return Err(fail("the package files are not the pinned ones"));
            }
            let _ = self.verified.set(());
        }
        Ok(())
    }
}

pub struct GenerateRequest<'a> {
    pub client: Client,
    /// The account's approved features.
    pub features: &'a [Feature],
    /// A checkout of the source revision, the run's working directory.
    pub checkout: &'a Path,
    /// The input roots in order: ADE's own `.rulesync` first, then the owner's snapshots. A later
    /// root wins (1.7 step 1).
    pub input_roots: &'a [PathBuf],
    /// A fresh, empty private directory. It is `HOME` and `HOME_DIR` of the run.
    pub scratch: &'a Path,
}

/// The arguments after the entry: `generate --global --input-roots <checkout>/.rulesync
/// [<scratch>/owner-tree] --targets <one client> --features ... --json`. The owner's snapshot comes
/// second, so his item wins over ADE's item of the same name (1.7 step 1). There is no
/// `--delete`: at v46.0.0 it is a switch without a value, and leaving it out keeps the orphan
/// sweep off.
pub fn arguments(client: Client, features: &[Feature], input_roots: &[PathBuf]) -> Vec<String> {
    let features: Vec<&str> = features.iter().map(|feature| feature.name()).collect();
    let mut args = vec!["generate".to_owned(), "--global".to_owned()];
    args.push("--input-roots".to_owned());
    args.extend(
        input_roots
            .iter()
            .map(|root| root.to_string_lossy().into_owned()),
    );
    args.extend(
        [
            "--targets",
            client.rulesync_target(),
            "--features",
            &features.join(","),
            "--json",
        ]
        .map(str::to_owned),
    );
    args
}

/// The whole environment of the run: global mode follows `HOME_DIR`, else `HOME` (1.3), and on
/// Windows Node's `os.homedir()` reads `USERPROFILE`. Nothing of ADE's or the owner's
/// environment passes.
pub fn environment(scratch: &Path) -> Environment {
    let mut env = Environment::new();
    for name in ["HOME", "HOME_DIR", "USERPROFILE"] {
        env.set(name, scratch.as_os_str());
    }
    env.set("NO_COLOR", "1");
    if let Some(root) = std::env::var_os("SystemRoot") {
        env.set("SystemRoot", root);
    }
    env
}

/// Runs the pinned Rulesync in scratch and reads its plan. Writes only below `request.scratch`.
pub fn generate(
    platform: &Platform,
    runtime: &Runtime,
    request: &GenerateRequest<'_>,
) -> Result<Plan, ProjectionError> {
    let mut args = vec![runtime.package_dir.join(ENTRY).into_os_string()];
    args.extend(
        arguments(request.client, request.features, request.input_roots)
            .into_iter()
            .map(Into::into),
    );
    let spec = LaunchSpec {
        program: runtime.node.clone(),
        args,
        cwd: request.checkout.to_owned(),
        env: environment(request.scratch),
        tag: format!("homes.rulesync:{}", uuid::Uuid::now_v7()),
        sandbox: None,
    };
    let (code, output) = capture_vendor_output(platform, &spec, RUN_TIMEOUT, OUTPUT_LIMIT)
        .ok_or_else(|| ProjectionError::new(Reason::Rulesync, "the run did not start"))?;
    // The document first, so a failed run keeps its error code; then the exit status, because a
    // run that timed out, was cut off or exited with a failure is not a finished run.
    let plan = plan::read_document(&output)?;
    if code != Some(0) {
        return Err(ProjectionError::new(
            Reason::Rulesync,
            "the run did not exit cleanly",
        ));
    }
    plan.check(request.features)?;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_the_one_of_section_1_7_without_a_delete_switch() {
        let roots = [
            PathBuf::from("/c/.rulesync"),
            PathBuf::from("/s/owner-tree"),
        ];
        assert_eq!(
            arguments(Client::Codex, &[Feature::Rules, Feature::Mcp], &roots),
            [
                "generate",
                "--global",
                "--input-roots",
                "/c/.rulesync",
                "/s/owner-tree",
                "--targets",
                "codexcli",
                "--features",
                "rules,mcp",
                "--json"
            ]
        );
        assert!(
            !arguments(Client::ClaudeCode, &Feature::ALL, &roots).contains(&"--delete".to_owned())
        );
    }

    #[test]
    fn the_environment_names_only_the_scratch_home() {
        let scratch = Path::new("/state/projection-scratch/a/1");
        let env = environment(scratch);
        for name in ["HOME", "HOME_DIR", "USERPROFILE"] {
            assert_eq!(
                env.get(std::ffi::OsStr::new(name)),
                Some(scratch.as_os_str())
            );
        }
        assert!(env.get(std::ffi::OsStr::new("PATH")).is_none());
    }

    #[test]
    fn a_lock_file_pins_the_version_with_its_integrity() {
        let line = format!(
            r#"    "rulesync": ["rulesync@{PINNED_VERSION}", "", {{ "dependencies": {{}} }}, "{PINNED_INTEGRITY}"],"#
        );
        assert!(lock_pins_package(&line));
        assert!(!lock_pins_package(&line.replace("46.0.0", "46.0.1")));
        assert!(!lock_pins_package(&line.replace("sha512-l", "sha512-m")));
    }
}
