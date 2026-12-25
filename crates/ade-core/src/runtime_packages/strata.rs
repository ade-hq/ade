//! Reviewed Strata packaging profiles. Model installation is a separate operation.

mod bridge;
pub mod serving;

use std::{
    ffi::OsString,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use crate::homes::provision::archive::Links;

use ade_platform::{Environment, HostOs, Platform, host_os, open_regular_nofollow};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

use super::{
    Failure, INVENTORY, InstallJob, Inventory, Package, Slot, Store,
    install::{ArchiveFormat, ArchivePin, executable, invalid_archive, stage_package},
};

const RELEASE: &str = "0.2.33";
const COMPONENT_VERSION: &str = "0.1.83";
pub(crate) const RUNTIME: &str = "strata";
const CONFIG: &str = "run-config.json";
const WEIGHT_MANIFEST: &str = "inkling-2-mini-sq-15";
const WEIGHT_MANIFEST_BYTES: &[u8] = include_bytes!("strata-weights.json");
const CONTROL: &str = "control";
const ENGINE: &str = "engine";
const CONTROL_MODULE: &str = "strata_control.management";
const TAR_MARGIN: u64 = 32 * 1024 * 1024;

struct Profile {
    platform: &'static str,
    backend: &'static str,
    variant: &'static str,
    control: Asset,
    engine: Asset,
    engine_manifest: &'static str,
}

struct Asset {
    sha256: &'static str,
    bytes: u64,
    installed_bytes: u64,
}

// Archive hashes and lengths agree in GitHub's release API, SHA256SUMS.txt and strata-feed.json.
const LINUX: Profile = Profile {
    platform: "linux-x86_64",
    backend: "hip",
    variant: "rx7900",
    control: Asset {
        sha256: "128fef84f3cf8ea335133f93b7aaf44882514ae5e1cd0e4db8dc14459ba8c2dd",
        bytes: 96_812_207,
        installed_bytes: 341_270_338,
    },
    engine: Asset {
        sha256: "c5cf87f2140573d1b0e33fcfc914cadf47b52ed5efbd32f714b8471f65d8edba",
        bytes: 97_866_650,
        installed_bytes: 311_814_051,
    },
    engine_manifest: "1cee445592f634c1f558bbaf975db964c11ac359e1674abb5f2d24d0f3baee77",
};
const MACOS: Profile = Profile {
    platform: "macos-arm64",
    backend: "metal",
    variant: "",
    control: Asset {
        sha256: "9c8065fa7898e93f2c0db27705289df34389619729bc0ba71f282a8dac5b34dc",
        bytes: 43_989_337,
        installed_bytes: 135_179_399,
    },
    engine: Asset {
        sha256: "37c7bf316cc3105ac2d5fb15b607c1ccf3a559ff87bef8d96c51f99ab438ae54",
        bytes: 1_074_567,
        installed_bytes: 2_872_316,
    },
    engine_manifest: "63a97b2bdbc759fa4dac7f3866a8faded7a35a679b84ce4a1df17a3b44d7794e",
};
const WINDOWS: Profile = Profile {
    platform: "windows-x86_64",
    backend: "hip",
    variant: "rdna3",
    control: Asset {
        sha256: "1fc43802429150967a2bcbe511162e4c9ae7ba058a46c331e453eddb69ba6382",
        bytes: 63_808_642,
        installed_bytes: 209_209_415,
    },
    engine: Asset {
        sha256: "a9074c8bdb2dcaa172c8b48fe409a2e0ee587813161e0d5f571aa75abc7f8322",
        bytes: 55_436_194,
        installed_bytes: 169_591_803,
    },
    engine_manifest: "d69de9f9fcc05df592bbdc997948ed3509fe2bd2e6aae041779bbd3026b56c52",
};

impl Profile {
    fn current() -> Result<&'static Self, Failure> {
        match (host_os(), std::env::consts::ARCH) {
            (HostOs::Linux, "x86_64") => Ok(&LINUX),
            (HostOs::Macos, "aarch64") => Ok(&MACOS),
            (HostOs::Windows, "x86_64") => Ok(&WINDOWS),
            _ => Err(Failure::Unqualified),
        }
    }

    fn archives(&self) -> Vec<ArchivePin> {
        let windows = self.platform == WINDOWS.platform;
        let control_format = if windows { "zip" } else { "tar.gz" };
        let control_name = format!(
            "strata-control-{COMPONENT_VERSION}-{}.{control_format}",
            self.platform
        );
        let mut engine_name = format!(
            "strata-inkling-{COMPONENT_VERSION}-{}-{}",
            self.platform, self.backend
        );
        if !self.variant.is_empty() {
            engine_name.push('-');
            engine_name.push_str(self.variant);
        }
        engine_name.push_str(".tar.gz");
        vec![
            self.control.pin(
                CONTROL,
                &control_name,
                if windows {
                    ArchiveFormat::Zip {
                        links: Links::Refuse,
                    }
                } else {
                    ArchiveFormat::TarGz {
                        internal_links: true,
                    }
                },
            ),
            self.engine.pin(
                ENGINE,
                &engine_name,
                ArchiveFormat::TarGz {
                    internal_links: false,
                },
            ),
        ]
    }

    fn config(&self) -> RunConfig {
        let windows = self.platform == WINDOWS.platform;
        RunConfig {
            schema_version: 1,
            release: RELEASE.into(),
            component_version: COMPONENT_VERSION.into(),
            platform: self.platform.into(),
            backend: self.backend.into(),
            variant: self.variant.into(),
            control_sha256: self.control.sha256.into(),
            engine_sha256: self.engine.sha256.into(),
            engine_manifest_sha256: self.engine_manifest.into(),
            python: if windows {
                "control/python/python.exe"
            } else {
                "control/python/bin/python3.12"
            }
            .into(),
            engine: if windows {
                "engine/strata-inkling.exe"
            } else {
                "engine/strata-inkling"
            }
            .into(),
            weight_manifest: WEIGHT_MANIFEST.into(),
            weight_manifest_sha256: hex::encode(Sha256::digest(WEIGHT_MANIFEST_BYTES)),
        }
    }
}

impl Asset {
    fn pin(&self, directory: &'static str, name: &str, format: ArchiveFormat) -> ArchivePin {
        ArchivePin {
            format,
            directory,
            url: format!("https://github.com/Niko1221/Strata/releases/download/v{RELEASE}/{name}")
                .parse()
                .expect("reviewed Strata release URL"),
            sha256: hex::decode(self.sha256)
                .expect("reviewed Strata release digest")
                .try_into()
                .expect("SHA-256 length"),
            download_bytes: self.bytes,
            unpacked_limit: self.installed_bytes + TAR_MARGIN,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RunConfig {
    schema_version: u32,
    release: String,
    component_version: String,
    platform: String,
    backend: String,
    variant: String,
    control_sha256: String,
    engine_sha256: String,
    engine_manifest_sha256: String,
    python: PathBuf,
    engine: PathBuf,
    weight_manifest: String,
    weight_manifest_sha256: String,
}

impl RunConfig {
    fn check_components(&self, root: &Path) -> Result<(), Failure> {
        let control = root.join(CONTROL);
        let version = read_small(&control, CONTROL, "VERSION", 128)?;
        if std::str::from_utf8(&version).map(str::trim) != Ok(self.component_version.as_str()) {
            return Err(invalid_archive(
                CONTROL,
                "VERSION differs from the pinned component version",
            ));
        }
        open_regular_nofollow(&control.join("strata.py")).map_err(|_| {
            invalid_archive(CONTROL, "strata.py is missing or is not a regular file")
        })?;
        open_regular_nofollow(&control.join("strata_control/management.py")).map_err(|_| {
            invalid_archive(
                CONTROL,
                "strata_control/management.py is missing or is not a regular file",
            )
        })?;
        executable(root, &self.engine).map_err(|_| {
            invalid_archive(
                ENGINE,
                "the pinned engine entrypoint is missing or not executable",
            )
        })?;

        let manifest = read_small(
            &root.join(ENGINE),
            ENGINE,
            "engine-component.json",
            1024 * 1024,
        )?;
        if hex::encode(Sha256::digest(&manifest)) != self.engine_manifest_sha256 {
            return Err(invalid_archive(
                ENGINE,
                "engine-component.json SHA-256 differs from the pin",
            ));
        }
        let manifest: EngineManifest = serde_json::from_slice(&manifest)
            .map_err(|_| invalid_archive(ENGINE, "engine-component.json has an invalid format"))?;
        for (matches, field) in [
            (manifest.schema_version == 2, "schema_version"),
            (manifest.id == "strata-inkling", "id"),
            (manifest.shape == "inkling2", "shape"),
            (manifest.version == self.component_version, "version"),
            (manifest.platform == self.platform, "platform"),
            (manifest.backend == self.backend, "backend"),
            (manifest.variant == self.variant, "variant"),
            (
                Some(manifest.entrypoint.as_os_str()) == self.engine.file_name(),
                "entrypoint",
            ),
        ] {
            if !matches {
                return Err(invalid_archive(
                    ENGINE,
                    &format!("engine-component.json {field} differs from the pin"),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct EngineManifest {
    schema_version: u32,
    id: String,
    shape: String,
    version: String,
    platform: String,
    backend: String,
    #[serde(default)]
    variant: String,
    entrypoint: PathBuf,
}

pub struct StrataPackages {
    store: Store,
}

/// The slot stays locked while the caller uses the prepared paths.
pub struct ManagementEntrypoint {
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub args: Vec<OsString>,
    pub env: Environment,
    pub engine: PathBuf,
    pub state: PathBuf,
    config: RunConfig,
    slot: Slot,
}

impl StrataPackages {
    pub fn new(platform: &Platform) -> Self {
        Self {
            store: Store::new(platform),
        }
    }

    pub fn inventory(&self) -> Result<Inventory, Failure> {
        self.store.inventory(RUNTIME)
    }

    pub fn stage(&self, handle: &Handle) -> Result<InstallJob, Failure> {
        let profile = Profile::current()?;
        self.stage_tuple(handle, profile, profile.archives())
    }

    fn stage_tuple(
        &self,
        handle: &Handle,
        profile: &Profile,
        archives: Vec<ArchivePin>,
    ) -> Result<InstallJob, Failure> {
        self.stage_config(handle, profile.config(), archives)
    }

    fn stage_config(
        &self,
        handle: &Handle,
        config: RunConfig,
        archives: Vec<ArchivePin>,
    ) -> Result<InstallJob, Failure> {
        let bytes = serde_json::to_vec(&config).map_err(|_| Failure::InvalidPin)?;
        let package = Package {
            version: config.release.clone(),
            sha256: Sha256::digest(&bytes).into(),
            download_bytes: archives.iter().map(|archive| archive.download_bytes).sum(),
            executable: config.python.clone(),
            directory: uuid::Uuid::now_v7(),
        };
        stage_package(
            &self.store,
            handle,
            RUNTIME,
            archives,
            package,
            move |slot, root| {
                config.check_components(root)?;
                slot.ensure_private_dir(&slot.path.join("state"))?;
                slot.create_private_file(&root.join(CONFIG))?
                    .write_all(&bytes)?;
                Ok(())
            },
        )
    }

    /// Select the exact staged tuple while stopped. This does not attest GPU readiness.
    pub fn select_staged(&self, expected: &Package) -> Result<Inventory, Failure> {
        Profile::current()?;
        let slot = self.store.lock_package_slot(RUNTIME)?;
        let mut inventory = slot.inventory()?;
        if inventory.staged.as_ref() != Some(expected) {
            return Err(Failure::PackageMissing);
        }
        read_config(&slot.package_dir(expected), expected)?;
        inventory.previous = inventory.active.take();
        inventory.active = inventory.staged.take();
        slot.save(INVENTORY, &inventory)?;
        Ok(inventory)
    }

    pub fn rollback(&self) -> Result<Inventory, Failure> {
        Profile::current()?;
        let slot = self.store.lock_package_slot(RUNTIME)?;
        let inventory = slot.inventory()?;
        let previous = inventory.previous.as_ref().ok_or(Failure::PackageMissing)?;
        read_config(&slot.package_dir(previous), previous)?;
        slot.rollback()
    }

    /// Resolve the Python bridge and engine from the same retained tuple.
    pub fn management_entrypoint(
        &self,
        package: &Package,
    ) -> Result<ManagementEntrypoint, Failure> {
        Profile::current()?;
        let slot = self.store.lock_package_slot(RUNTIME)?;
        let inventory = slot.inventory()?;
        if ![inventory.active, inventory.previous, inventory.staged]
            .iter()
            .flatten()
            .any(|entry| entry == package)
        {
            return Err(Failure::PackageMissing);
        }
        let root = slot.package_dir(package);
        let config = read_config(&root, package)?;
        let state = slot.path.join("state");
        let temp = state.join("tmp");
        let components = state.join("components");
        for path in [&state, &temp, &components] {
            slot.ensure_private_dir(path)?;
        }
        let mut env = Environment::new();
        for name in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
            "STRATA_HOME",
        ] {
            env.set(name, state.as_os_str());
        }
        for name in ["TMP", "TEMP", "TMPDIR"] {
            env.set(name, temp.as_os_str());
        }
        env.set("STRATA_COMPONENTS_DIR", components.as_os_str());
        if host_os() == HostOs::Windows
            && let Some(system_root) = std::env::var_os("SystemRoot")
        {
            env.set("SystemRoot", system_root);
        }
        Ok(ManagementEntrypoint {
            program: executable(&root, &config.python)?,
            cwd: root.join(CONTROL),
            args: bridge::module_args(CONTROL_MODULE),
            env,
            engine: executable(&root, &config.engine)?,
            state,
            config,
            slot,
        })
    }
}

fn read_config(root: &Path, package: &Package) -> Result<RunConfig, Failure> {
    let bytes = read_small(root, RUNTIME, CONFIG, 8192)?;
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    if digest != package.sha256 {
        return Err(Failure::DigestMismatch);
    }
    let config: RunConfig = serde_json::from_slice(&bytes)
        .map_err(|_| invalid_archive(RUNTIME, "run-config.json has an invalid format"))?;
    if config.schema_version != 1
        || config.release != package.version
        || config.python != package.executable
    {
        return Err(invalid_archive(
            RUNTIME,
            "run-config.json differs from the retained package",
        ));
    }
    config.check_components(root)?;
    Ok(config)
}

fn read_small(
    root: &Path,
    component: &str,
    file: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    open_regular_nofollow(&root.join(file))
        .and_then(|file| file.take(max_bytes + 1).read_to_end(&mut bytes))
        .map_err(|error| {
            invalid_archive(component, &format!("cannot read {file}: {}", error.kind()))
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(invalid_archive(
            component,
            &format!("{file} exceeds its size limit"),
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;
