//! ADE's own copy of Rulesync (1.11), pinned to one version with its registry integrity, and the
//! scratch run of 1.7 step 1. No network is used: `generate` reads a checkout and writes one
//! directory, and ADE passes it nothing else.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use ade_platform::{Environment, LaunchSpec, Platform};
use serde_json::Value;

use super::{
    Client, Feature, ProjectionError, Reason,
    fs::HomeFs,
    plan::{self, Plan},
};
use crate::accounts::probe::capture_vendor_output;

pub const PINNED_VERSION: &str = "46.0.0";
/// The npm registry integrity of the `rulesync@46.0.0` tarball, as `bun.lock` records it.
pub const PINNED_INTEGRITY: &str = "sha512-lHcbg2ERQzAiLMou/fDLCuOyK0iY7sHT2/FK+Zzt5EfvDRnGjV/nmVExLTWKnkxNmWH1ukMEANdFgwKN0N8sXg==";
pub const PINNED_LICENSE: &str = "MIT";
/// The package's executable entry, relative to the package folder.
pub const ENTRY: &str = "dist/cli/index.js";

const RUN_TIMEOUT: Duration = Duration::from_secs(120);
const OUTPUT_LIMIT: u64 = 8 * 1024 * 1024;
const MANIFEST_LIMIT: u64 = 1024 * 1024;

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
}

impl Runtime {
    pub fn new(node: PathBuf, package_dir: PathBuf) -> Self {
        Runtime { node, package_dir }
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
            Ok(meta) if meta.kind == super::fs::EntryKind::File => Ok(()),
            _ => Err(fail("the package has no entry")),
        }
    }
}

pub struct GenerateRequest<'a> {
    pub client: Client,
    /// The account's approved features.
    pub features: &'a [Feature],
    /// A checkout of the source revision, the run's working directory.
    pub checkout: &'a Path,
    /// The owner's snapshot folder (1.6), the second input root, when his tree was read.
    pub owner_tree: Option<&'a Path>,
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
    // Absolute and without `..`: Rulesync refuses a path that traverses.
    let mut input_roots = vec![request.checkout.join(".rulesync")];
    input_roots.extend(request.owner_tree.map(Path::to_owned));
    let mut args = vec![runtime.package_dir.join(ENTRY).into_os_string()];
    args.extend(
        arguments(request.client, request.features, &input_roots)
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
    let (_, output) = capture_vendor_output(platform, &spec, RUN_TIMEOUT, OUTPUT_LIMIT)
        .ok_or_else(|| ProjectionError::new(Reason::Rulesync, "the run did not start"))?;
    let plan = plan::read_document(&output)?;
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
