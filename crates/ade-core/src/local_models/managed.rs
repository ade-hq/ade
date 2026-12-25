//! Reviewed runtime pins and the Ollama adapter for its owned package slot.

use std::{
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use ade_platform::{Environment, HostOs, Paths, Platform, host_os};
use serde::{Deserialize, Serialize};
use tokio::{runtime::Handle, sync::watch};

use crate::runtime_packages::{
    Failure, InstallJob, InstallPhase, InstallProgress, PackagePin, ProcessState, Qualification,
    StartPackage, Store, Supervisor,
};

use super::{Ollama, State, busy, llama::MODEL_READY_BOUND};
use crate::wire::local_models::Action;

pub(super) const LLAMA_SLOT: &str = "llama-server";
const LLAMA_VERSION: &str = "b13361";
const LLAMA_LINUX_SHA256: &str = "8a5ea845a3630203d1e0c5fe492b6e31b148a267374456106e0b6dcfe0259274";
const LLAMA_MACOS_SHA256: &str = "37b5ee4943c0beba867aa256c050c895eaf85ba7c238afbe09a3bf4e75568dc9";
const LLAMA_WINDOWS_SHA256: &str =
    "1f5697de2e5a40aedc7ac3397603e1ff48babf8ee0e9fdabbb48155e68ba30dd";

pub(super) fn llama_pin() -> Option<PackagePin> {
    if Store::qualification() == Qualification::Unqualified {
        return None;
    }
    let os = host_os();
    let arch = std::env::consts::ARCH;
    let (asset, sha256, download_bytes, unpacked_bytes) = match (os, arch) {
        (HostOs::Linux, "x86_64") => (
            "ubuntu-vulkan-x64.tar.gz",
            LLAMA_LINUX_SHA256,
            28_895_798,
            75_991_040,
        ),
        (HostOs::Macos, "aarch64") => (
            "macos-arm64.tar.gz",
            LLAMA_MACOS_SHA256,
            17_622_670,
            45_673_472,
        ),
        (HostOs::Windows, "x86_64") => (
            "win-cpu-x64.zip",
            LLAMA_WINDOWS_SHA256,
            27_350_584,
            71_751_965,
        ),
        _ => return None,
    };
    Some(PackagePin {
        runtime: LLAMA_SLOT.into(),
        version: LLAMA_VERSION.into(),
        os,
        arch: arch.into(),
        url: format!(
            "https://github.com/ggml-org/llama.cpp/releases/download/{LLAMA_VERSION}/llama-{LLAMA_VERSION}-bin-{asset}"
        )
        .parse()
        .expect("reviewed llama.cpp URL"),
        sha256: hex::decode(sha256)
            .expect("reviewed llama.cpp digest")
            .try_into()
            .expect("SHA-256 length"),
        download_bytes,
        unpacked_limit: unpacked_bytes + INSTALL_MARGIN,
        executable: if os == HostOs::Windows {
            "llama-server.exe".into()
        } else {
            format!("llama-{LLAMA_VERSION}/llama-server").into()
        },
    })
}

const SLOT: &str = "ollama";
const VERSION: &str = "0.40.22";
const LINUX_AMD64_SHA256: &str = "6145ff43ff5238ad5ff4ddec271f45ab87e6f068dd6be8c288b95417e78c4bc2";
const LINUX_ARM64_SHA256: &str = "4bb660af9bfc4314f88ee6645860b95c261be56a1c8eaf1614cc97330dbaad1a";
const DARWIN_SHA256: &str = "52d17a0e4611b998c30aab437361a93503e0a9d0c9dc89e8f7eec21794aaa042";
const WINDOWS_AMD64_SHA256: &str =
    "8c07d3b7cdc20d8d5a5e129b44f2001e1bd55a06623c448ddcfa91673103f0a8";
const WINDOWS_ARM64_SHA256: &str =
    "5365065ba4c90299453726ad209fbe018afca1f135e120ba0b2a3461e11797b7";
// Space for filesystem allocation and package metadata above the measured tar stream or the
// zip's file sizes.
const INSTALL_MARGIN: u64 = 128 * 1024 * 1024;

/// The reviewed base archive of the pinned release for this OS and architecture.
fn reviewed_pin() -> Option<PackagePin> {
    let os = host_os();
    let arch = std::env::consts::ARCH;
    let (asset, sha256, download_bytes, unpacked_bytes, executable) = match (os, arch) {
        (HostOs::Linux, "x86_64") => (
            "linux-amd64.tar.zst",
            LINUX_AMD64_SHA256,
            1_681_162_041,
            2_714_685_440,
            "bin/ollama",
        ),
        (HostOs::Linux, "aarch64") => (
            "linux-arm64.tar.zst",
            LINUX_ARM64_SHA256,
            1_739_627_593,
            2_493_696_000,
            "bin/ollama",
        ),
        // One archive with a universal binary serves Apple Silicon and Intel Macs.
        (HostOs::Macos, "aarch64" | "x86_64") => (
            "darwin.tgz",
            DARWIN_SHA256,
            193_525_367,
            629_196_800,
            "ollama",
        ),
        (HostOs::Windows, "x86_64") => (
            "windows-amd64.zip",
            WINDOWS_AMD64_SHA256,
            1_770_695_005,
            2_428_098_063,
            "ollama.exe",
        ),
        (HostOs::Windows, "aarch64") => (
            "windows-arm64.zip",
            WINDOWS_ARM64_SHA256,
            463_763_163,
            619_631_791,
            "ollama.exe",
        ),
        _ => return None,
    };
    Some(PackagePin {
        runtime: SLOT.into(),
        version: VERSION.into(),
        os,
        arch: arch.into(),
        url: format!(
            "https://github.com/ollama/ollama/releases/download/v{VERSION}/ollama-{asset}"
        )
        .parse()
        .expect("reviewed Ollama URL"),
        sha256: hex::decode(sha256)
            .expect("reviewed Ollama digest")
            .try_into()
            .expect("SHA-256 length"),
        download_bytes,
        unpacked_limit: unpacked_bytes + INSTALL_MARGIN,
        executable: executable.into(),
    })
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Transition {
    Starting,
    Stopping,
    RollingBack,
}

/// Stop during a transition: ends a start or rollback, and changes nothing while a stop runs.
/// False without a transition, when Stop is an ordinary command.
pub(super) fn stop_start(
    transition: &mut Option<Transition>,
    stop: &mut Option<watch::Sender<bool>>,
) -> bool {
    if transition.is_none() {
        return false;
    }
    if let Some(stop) = stop.take() {
        let _ = stop.send(true);
        *transition = Some(Transition::Stopping);
    }
    true
}

#[derive(Deserialize, Serialize)]
pub struct ManagedView {
    pub(super) pin_version: String,
    pub(super) download_bytes: u64,
    pub(super) installed_version: Option<String>,
    pub(super) staged_version: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) staged_failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) storage_path: Option<String>,
    pub(super) can_install: bool,
    pub(super) can_rollback: bool,
    pub(super) process: ProcessState,
    pub(super) transition: Option<Transition>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) can_stop: bool,
    pub(super) install: Option<InstallProgress>,
    pub(super) failure: Option<Failure>,
}

impl ManagedView {
    pub(super) fn lost_process(&self) -> bool {
        self.transition.is_none()
            && matches!(
                self.process,
                ProcessState::Crashed { .. } | ProcessState::Failed { .. }
            )
    }
}

#[derive(Default)]
struct Activity {
    transition: Option<Transition>,
    /// Ends the start in progress. Taken by the first Stop.
    stop: Option<watch::Sender<bool>>,
    install: Option<InstallJob>,
    failure: Option<Failure>,
    failed_staged_version: Option<String>,
}

pub(super) struct Managed {
    paths: Arc<dyn Paths>,
    pin: PackagePin,
    store: Store,
    supervisor: Arc<Mutex<Supervisor>>,
    activity: Arc<Mutex<Activity>>,
}

impl Managed {
    pub(super) fn new(platform: &Platform) -> Option<Self> {
        // Core reports Ollama as unsupported on macOS and Windows until it turns their pins on
        // (ADE-23 part B), so the page offers no managed install there before that.
        if host_os() != HostOs::Linux {
            return None;
        }
        reviewed_pin().map(|pin| Self::with_pin(platform, pin))
    }

    fn with_pin(platform: &Platform, pin: PackagePin) -> Self {
        Self {
            paths: platform.paths.clone(),
            pin,
            store: Store::new(platform),
            // Ollama answers nobody before its search for graphics devices ends, and allows
            // itself 30 s a pass on macOS and Linux and 90 s on Windows.
            supervisor: Arc::new(Mutex::new(
                Supervisor::new(platform, SLOT.into()).with_readiness_timeout(MODEL_READY_BOUND),
            )),
            activity: Arc::default(),
        }
    }

    pub(super) fn models_dir(&self) -> PathBuf {
        self.home().join("models")
    }

    fn directory(&self) -> PathBuf {
        self.paths.dirs().data.join("runtimes").join(SLOT)
    }

    fn home(&self) -> PathBuf {
        self.directory().join("home")
    }

    pub(super) fn snapshot(&self) -> ManagedView {
        let activity = self.activity.lock().expect("managed Ollama activity");
        let transition = activity.transition;
        let can_stop = activity.stop.is_some();
        let install = activity.install.as_ref().map(InstallJob::progress);
        let failure = activity.failure;
        let process = if transition.is_some() {
            ProcessState::Stopped
        } else {
            self.supervisor
                .lock()
                .expect("managed Ollama supervisor")
                .status()
        };
        let failed_staged_version = activity.failed_staged_version.clone();
        drop(activity);
        let inventory = self.store.inventory(SLOT);
        let failure = failure.or_else(|| inventory.as_ref().err().copied());
        let inventory = inventory.unwrap_or_default();
        let can_install = ![&inventory.active, &inventory.staged]
            .into_iter()
            .flatten()
            .any(|package| {
                package.version == self.pin.version && package.sha256 == self.pin.sha256
            });
        let staged_failed = inventory
            .staged
            .as_ref()
            .is_some_and(|package| failed_staged_version.as_ref() == Some(&package.version));
        let storage_path = (inventory.active.is_some() || inventory.staged.is_some())
            .then(|| self.directory().to_string_lossy().into_owned());
        ManagedView {
            pin_version: self.pin.version.clone(),
            download_bytes: self.pin.download_bytes,
            installed_version: inventory.active.map(|package| package.version),
            staged_version: inventory.staged.map(|package| package.version),
            staged_failed,
            storage_path,
            can_install,
            can_rollback: inventory.previous.is_some(),
            process,
            transition,
            can_stop,
            install,
            failure,
        }
    }

    pub(super) fn running_operation(&self) -> bool {
        let activity = self.activity.lock().expect("managed Ollama activity");
        activity.transition.is_some()
            || activity.install.as_ref().is_some_and(|install| {
                !matches!(
                    install.progress().phase,
                    InstallPhase::Installed | InstallPhase::Cancelled | InstallPhase::Failed
                )
            })
    }

    pub(super) fn stop_start(&self) -> bool {
        let mut activity = self.activity.lock().expect("managed Ollama activity");
        let activity = &mut *activity;
        stop_start(&mut activity.transition, &mut activity.stop)
    }

    pub(super) fn cancel_install(&self) {
        if let Some(install) = &self
            .activity
            .lock()
            .expect("managed Ollama activity")
            .install
        {
            install.cancel();
        }
    }

    pub(super) fn command(
        &self,
        runtime: &Handle,
        state: Arc<Mutex<State>>,
        action: &Action,
    ) -> Result<(), crate::wire::common::Error<crate::wire::common::ErrorCode>> {
        if self.running_operation() {
            return Err(busy());
        }
        let snapshot = self.snapshot();
        let mut activity = self.activity.lock().expect("managed Ollama activity");
        activity.failure = None;
        if *action == Action::InstallManaged {
            if snapshot.can_install {
                activity.install = None;
                // The macOS archive links its libraries within the archive.
                match self.store.install_linked_archive(runtime, self.pin.clone()) {
                    Ok(job) => activity.install = Some(job),
                    Err(failure) => activity.failure = Some(failure),
                }
            }
            return Ok(());
        }
        let (transition, package) = match action {
            Action::StartManaged => (
                Transition::Starting,
                Some(if snapshot.installed_version.is_some() {
                    StartPackage::Active
                } else {
                    StartPackage::Staged
                }),
            ),
            Action::ActivateManaged => (Transition::Starting, Some(StartPackage::Staged)),
            Action::StopManaged => (Transition::Stopping, None),
            Action::RollbackManaged => (Transition::RollingBack, Some(StartPackage::Previous)),
            _ => unreachable!("only managed runtime commands"),
        };
        // Ignore duplicate starts. Activation and rollback explicitly replace the owned child.
        if *action == Action::StartManaged
            && matches!(snapshot.process, ProcessState::Running { .. })
        {
            return Ok(());
        }
        let package_available = match package {
            Some(StartPackage::Active) => snapshot.installed_version.is_some(),
            Some(StartPackage::Staged) => snapshot.staged_version.is_some(),
            Some(StartPackage::Previous) => snapshot.can_rollback,
            None => true,
        };
        if !package_available {
            activity.failure = Some(Failure::PackageMissing);
            return Ok(());
        }
        // A staged download is now represented by inventory, not the completed progress card.
        activity.install = None;
        activity.transition = Some(transition);
        let (stop_sender, stop) = watch::channel(false);
        activity.stop = package.is_some().then_some(stop_sender);
        drop(activity);

        let activity = self.activity.clone();
        let supervisor = self.supervisor.clone();
        let paths = self.paths.clone();
        let home = self.home();
        let handle = runtime.clone();
        let restore_active =
            matches!(package, Some(StartPackage::Staged)) && snapshot.installed_version.is_some();
        runtime.spawn_blocking(move || {
            let mut supervisor = supervisor.lock().expect("managed Ollama supervisor");
            let mut stopped = false;
            let mut result = supervisor.stop().and_then(|()| {
                stopped = true;
                package
                    .map(|which| {
                        handle.block_on(start(&mut supervisor, which, &stop, paths.as_ref(), &home))
                    })
                    .transpose()
            });
            let first_failure = result.as_ref().err().copied();
            crate::runtime_packages::probe(format!("operation ends {first_failure:?}"));
            let failed_update =
                restore_active && stopped && matches!(result, Err(Failure::Readiness));
            if failed_update {
                result = handle
                    .block_on(start(
                        &mut supervisor,
                        StartPackage::Active,
                        &stop,
                        paths.as_ref(),
                        &home,
                    ))
                    .map(Some);
            }
            // The lock settles a Stop that meets the end of the start: it is seen here, or it
            // finds no transition and is an ordinary stop.
            let mut current = activity.lock().expect("managed Ollama activity");
            if *stop.borrow() {
                drop(current);
                result = supervisor.end_start(result);
                current = activity.lock().expect("managed Ollama activity");
            }
            let mut activity = current;
            drop(supervisor);
            let failure = match &result {
                Err(Failure::Cancelled) => {
                    stopped = true;
                    None
                }
                Err(failure) => Some(*failure),
                Ok(_) => first_failure,
            };
            let mut state = state.lock().expect("local models state");
            match result {
                Ok(Some((api, probe))) => {
                    state.managed_api = Some(api);
                    state.job = None;
                    state.detected(Ok(probe), true);
                }
                Ok(None) | Err(_) if stopped && state.managed_api.take().is_some() => {
                    state.clear_managed();
                }
                _ => {}
            }
            activity.transition = None;
            activity.stop = None;
            activity.failure = failure;
            if failed_update {
                activity.failed_staged_version = snapshot.staged_version;
            } else if matches!(package, Some(StartPackage::Staged)) && failure.is_none() {
                activity.failed_staged_version = None;
            }
        });
        Ok(())
    }
}

/// A private home, the shared model store, a loopback port and no cloud models. Windows reads
/// the home from `USERPROFILE` and loads its system libraries through `SystemRoot`.
fn launch_environment(home: &Path, models: &Path, address: SocketAddr) -> Environment {
    let mut env = Environment::new();
    env.set("HOME", home.as_os_str());
    if host_os() == HostOs::Windows {
        env.set("USERPROFILE", home.as_os_str());
        if let Some(root) = std::env::var_os("SystemRoot") {
            env.set("SystemRoot", root);
        }
    } else {
        env.set("PATH", "/usr/bin:/bin");
    }
    env.set("OLLAMA_MODELS", models.as_os_str());
    env.set("OLLAMA_HOST", address.to_string());
    env.set("OLLAMA_NO_CLOUD", "1");
    env
}

type Probe = (String, Vec<crate::wire::local_models::InstalledModel>);

async fn start(
    supervisor: &mut Supervisor,
    which: StartPackage,
    stop: &watch::Receiver<bool>,
    paths: &dyn Paths,
    home: &Path,
) -> Result<(Ollama, Probe), Failure> {
    let address = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .map_err(|_| Failure::Process)?;
    crate::runtime_packages::probe(format!("port {address}"));
    let models = home.join("models");
    paths
        .ensure_private_dir(home)
        .map_err(|_| Failure::Storage)?;
    paths
        .ensure_private_dir(&models)
        .map_err(|_| Failure::Storage)?;
    let env = launch_environment(home, &models, address);
    let client = Ollama::new(format!("http://{address}"));
    let mut probe = None;
    let response = &mut probe;
    let api = &client;
    supervisor
        .start_until(
            stop,
            which,
            vec!["serve".into()],
            env,
            move |package| async move {
                loop {
                    if let Ok(result) = api.probe().await {
                        if result.0 != package.version {
                            return Err(Failure::Readiness);
                        }
                        *response = Some(result);
                        return Ok(());
                    }
                    // The supervisor bounds the whole readiness check.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
        )
        .await?;
    Ok((client, probe.expect("ready Ollama probe")))
}

#[cfg(test)]
mod tests;
