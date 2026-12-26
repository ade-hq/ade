//! What ADE pins about its own runtime: the Node release and the Rulesync closure.

use ade_platform::{HostOs, host_os};

/// The Node release ADE runs Rulesync with: Node 24 "Krypton", an LTS line (nodejs.org
/// `dist/index.json`: `v24.24.0`, `lts: Krypton`, released 2026-12-07). A new version is a new
/// folder from a new card; the runtime never upgrades itself.
pub const NODE_VERSION: &str = "24.24.0";

/// The Rulesync closure resolved from `bun.lock`: install path, `package@version`, registry
/// integrity, one tab-separated line each. The unit tests derive it from `bun.lock` again.
pub const CLOSURE: &str = include_str!("../../../runtime/rulesync-46.0.0.lock");

/// The digest of the whole installed `node_modules` folder: the SHA-256 of the sorted lines
/// `path NUL SHA-256 of the file` of every file below it, nested folders included (the format of
/// `rulesync::PINNED_TREE_DIGEST`). The tarballs are pinned by integrity and written by ADE's own
/// reader, so the installed tree is the same bytes everywhere. A changed pin or closure changes
/// this value too: `real_upstream_provisioning_matches_the_pins_and_runs` proves it against the
/// real registry.
pub const NODE_MODULES_DIGEST: &str =
    "bce84c35f3502428147a6e8e0d3b4cde8a538e8dd59c277f5f749457329dc0c5";

/// One Node archive and the bytes it must have, before and after extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodePin {
    pub version: String,
    /// The archive's file name below `<origin>/v<version>/`.
    pub archive: String,
    /// The SHA-256 of the archive, from the release's `SHASUMS256.txt`.
    pub archive_sha256: String,
    /// The SHA-256 of `bin/node` or `node.exe` inside it.
    pub binary_sha256: String,
}

impl NodePin {
    /// The executable's path after removing the archive's top-level directory.
    pub(super) fn binary_entry(&self) -> &'static str {
        if self.archive.ends_with(".zip") {
            "node.exe"
        } else {
            "bin/node"
        }
    }
}

/// A package of the closure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// The place below `node_modules`, with nested folders joined by `/`: `a/b` is
    /// `node_modules/a/node_modules/b`.
    pub install_path: String,
    pub name: String,
    pub version: String,
    /// `sha512-<base64>`, as the registry and `bun.lock` write it.
    pub integrity: String,
}

impl Package {
    /// The tarball's name on the registry: `@scope/name` is `@scope/name/-/name-1.0.0.tgz`.
    pub fn tarball_path(&self) -> String {
        let base = self.name.rsplit('/').next().unwrap_or(&self.name);
        format!("{}/-/{base}-{}.tgz", self.name, self.version)
    }

    /// The folders below `node_modules` that hold this package.
    pub fn folders(&self) -> Vec<String> {
        let mut folders = Vec::new();
        let mut parts = self.install_path.split('/');
        while let Some(part) = parts.next() {
            if part.starts_with('@') {
                folders.push(format!("{part}/{}", parts.next().unwrap_or_default()));
            } else {
                folders.push(part.to_owned());
            }
        }
        folders
    }
}

/// Everything provisioning is checked against. [`Pins::pinned`] is the one production value;
/// tests build their own around fake archives.
#[derive(Debug, Clone)]
pub struct Pins {
    pub node: NodePin,
    pub packages: Vec<Package>,
    /// The digest of the `rulesync` package folder (`rulesync::PINNED_TREE_DIGEST`).
    pub tree_digest: String,
    /// The digest of the whole `node_modules` folder ([`NODE_MODULES_DIGEST`]).
    pub node_modules_digest: String,
}

/// The pin of one platform, or `None` where ADE has no pin yet.
pub fn node_pin(os: HostOs, arch: &str) -> Option<NodePin> {
    let (platform, archive_sha256, binary_sha256) = match (os, arch) {
        (HostOs::Linux, "x86_64") => (
            "linux-x64",
            "dde10a3a9dc4b3a942ecd0aef322dd9ed3ad869eebe7988cfba8101efd6ea937",
            "33a44002e9325102d5c6b62ded489d780fa5de598991538bc3c83187718ce48f",
        ),
        (HostOs::Macos, "x86_64") => (
            "darwin-x64",
            "584e8ea7a28ae61bd74d550c23883026b6febf7c0def35588a0ff62128875272",
            "2e7ddcf69ddc3c213d7bf1e9d01cfa979e8b2d55473968f74c3f2f8d7de987b1",
        ),
        (HostOs::Macos, "aarch64") => (
            "darwin-arm64",
            "a729e07b7a04780eaf657544ab0a6d6c25a64a06f835cbc4caf50d9fe4126e14",
            "83f766c7d54f39f0f8f99bf6ae4364c1db505399c2fb270155d3d975d2789c37",
        ),
        (HostOs::Windows, "x86_64") => (
            "win32-x64",
            "97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc",
            "48d1892809ac34d21aed7b21b3fbf6d6a4273b34a6637215e02f2d8fcefcb38e",
        ),
        (HostOs::Windows, "aarch64") => (
            "win32-arm64",
            "e182bd1026a6811c5ef22d8380dcc0bbb78006f752ee911f830f9b418e0da22f",
            "d195496fd982b3eb399836039a4e94a110c887aa500d33ac3e4c0a4f347de096",
        ),
        _ => return None,
    };
    let archive = if let Some(cpu) = platform.strip_prefix("win32-") {
        format!("node-v{NODE_VERSION}-win-{cpu}.zip")
    } else {
        format!("node-v{NODE_VERSION}-{platform}.tar.gz")
    };
    Some(NodePin {
        version: NODE_VERSION.to_owned(),
        archive,
        archive_sha256: archive_sha256.to_owned(),
        binary_sha256: binary_sha256.to_owned(),
    })
}

/// The packages of a closure text. `None` for a line that is not three tab-separated fields or
/// whose package id is not `name@version`.
pub fn parse_closure(text: &str) -> Option<Vec<Package>> {
    let mut packages = Vec::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let mut fields = line.split('\t');
        let (install_path, id, integrity) = (fields.next()?, fields.next()?, fields.next()?);
        if fields.next().is_some() || install_path.is_empty() {
            return None;
        }
        let (name, version) = id.rsplit_once('@').filter(|(name, _)| !name.is_empty())?;
        packages.push(Package {
            install_path: install_path.to_owned(),
            name: name.to_owned(),
            version: version.to_owned(),
            integrity: integrity.to_owned(),
        });
    }
    (!packages.is_empty()).then_some(packages)
}

impl Pins {
    /// The pins of this build on this machine.
    pub fn pinned() -> Result<Pins, super::RuntimeError> {
        let node = node_pin(host_os(), std::env::consts::ARCH).ok_or_else(|| {
            super::RuntimeError::new(
                super::Step::Node,
                super::Failure::UnsupportedPlatform,
                "no pinned Node release for this system",
            )
        })?;
        let packages = parse_closure(CLOSURE).ok_or_else(|| {
            super::RuntimeError::new(
                super::Step::Rulesync,
                super::Failure::InstallFailed,
                "the built-in package list is unreadable",
            )
        })?;
        Ok(Pins {
            node,
            packages,
            tree_digest: crate::homes::rulesync::PINNED_TREE_DIGEST.to_owned(),
            node_modules_digest: NODE_MODULES_DIGEST.to_owned(),
        })
    }
}

/// The closure of `rulesync` as `bun.lock` records it, in the text form of [`CLOSURE`]: the
/// package, its dependencies and its peer dependencies that are not optional, each found the way
/// Node finds it (the package's own `node_modules`, then every folder above it).
#[cfg(test)]
pub fn closure_from_bun_lock(lock: &[u8]) -> Option<String> {
    use std::collections::BTreeSet;

    use serde_json::Value;

    let lock = crate::homes::jsonc::parse(lock)?;
    let packages = lock.get("packages")?.as_object()?;
    fn parent(path: &str) -> String {
        let mut parts: Vec<&str> = path.split('/').collect();
        let scoped = parts.len() >= 2 && parts[parts.len() - 2].starts_with('@');
        parts.truncate(parts.len() - if scoped { 2 } else { 1 });
        parts.join("/")
    }
    fn find(packages: &serde_json::Map<String, Value>, from: &str, name: &str) -> Option<String> {
        let mut base = from.to_owned();
        loop {
            let key = if base.is_empty() {
                name.to_owned()
            } else {
                format!("{base}/{name}")
            };
            if packages.contains_key(&key) {
                return Some(key);
            }
            if base.is_empty() {
                return None;
            }
            base = parent(&base);
        }
    }
    let mut seen = BTreeSet::new();
    let mut pending = vec!["rulesync".to_owned()];
    while let Some(key) = pending.pop() {
        if !seen.insert(key.clone()) {
            continue;
        }
        let meta = packages.get(&key)?.get(2);
        let names = |field: &str| -> Vec<String> {
            meta.and_then(|meta| meta.get(field))
                .and_then(Value::as_object)
                .map(|map| map.keys().cloned().collect())
                .unwrap_or_default()
        };
        let optional: BTreeSet<String> = meta
            .and_then(|meta| meta.get("optionalPeers"))
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let wanted = names("dependencies").into_iter().chain(
            names("peerDependencies")
                .into_iter()
                .filter(|name| !optional.contains(name)),
        );
        for name in wanted {
            pending.push(find(packages, &key, &name)?);
        }
    }
    let mut text = String::new();
    for line in CLOSURE.lines().filter(|line| line.starts_with('#')) {
        text.push_str(line);
        text.push('\n');
    }
    for key in seen {
        let entry = packages.get(&key)?;
        text.push_str(&format!(
            "{key}\t{}\t{}\n",
            entry.get(0)?.as_str()?,
            entry.get(3)?.as_str()?
        ));
    }
    Some(text)
}
