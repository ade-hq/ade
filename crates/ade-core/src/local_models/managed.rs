//! Reviewed runtime pins and the Ollama adapter for its owned package slot.

use std::{
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use ade_platform::{Environment, HostOs, Paths, Platform, host_os};
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;

use crate::runtime_packages::{
    Failure, InstallJob, InstallPhase, InstallProgress, PackagePin, ProcessState, Qualification,
    StartPackage, Store, Supervisor,
};

use super::{Ollama, State, busy};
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
const VERSION: &str = "0.0.0-none";
// Space for filesystem allocation and package metadata above the measured tar stream.
const INSTALL_MARGIN: u64 = 128 * 1024 * 1024;

fn reviewed_pin() -> Option<PackagePin> {
    if host_os() != HostOs::Linux {
        return None;
    }
    let arch = std::env::consts::ARCH;
    let (asset, sha256, download_bytes, unpacked_bytes) = match arch {
        "x86_64" => (
            "amd64",
            "6145ff43ff5238ad5ff4ddec271f45ab87e6f068dd6be8c288b95417e78c4bc2",
            1_681_162_041,
            2_714_685_440,
        ),
        "aarch64" => (
            "arm64",
            "4bb660af9bfc4314f88ee6645860b95c261be56a1c8eaf1614cc97330dbaad1a",
            1_739_627_593,
            2_493_696_000,
        ),
        _ => return None,
    };
    Some(PackagePin {
        runtime: SLOT.into(),
        version: VERSION.into(),
        os: HostOs::Linux,
        arch: arch.into(),
        url: format!(
            "https://github.com/ollama/ollama/releases/download/v{VERSION}/ollama-linux-{asset}.tar.zst"
        )
        .parse()
        .expect("reviewed Ollama URL"),
        sha256: hex::decode(sha256)
            .expect("reviewed Ollama digest")
            .try_into()
            .expect("SHA-256 length"),
        download_bytes,
        unpacked_limit: unpacked_bytes + INSTALL_MARGIN,
        executable: "bin/ollama".into(),
    })
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Transition {
    Starting,
    Stopping,
    RollingBack,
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
        reviewed_pin().map(|pin| Self::with_pin(platform, pin))
    }

    fn with_pin(platform: &Platform, pin: PackagePin) -> Self {
        Self {
            paths: platform.paths.clone(),
            pin,
            store: Store::new(platform),
            supervisor: Arc::new(Mutex::new(Supervisor::new(platform, SLOT.into()))),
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
                match self.store.install(runtime, self.pin.clone()) {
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
                        handle.block_on(start(&mut supervisor, which, paths.as_ref(), &home))
                    })
                    .transpose()
            });
            let mut failure = result.as_ref().err().copied();
            let failed_update =
                restore_active && stopped && matches!(result, Err(Failure::Readiness));
            if failed_update {
                result = handle
                    .block_on(start(
                        &mut supervisor,
                        StartPackage::Active,
                        paths.as_ref(),
                        &home,
                    ))
                    .map(Some);
                failure = result.as_ref().err().copied().or(failure);
            }
            drop(supervisor);
            let mut activity = activity.lock().expect("managed Ollama activity");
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

type Probe = (String, Vec<crate::wire::local_models::InstalledModel>);

async fn start(
    supervisor: &mut Supervisor,
    which: StartPackage,
    paths: &dyn Paths,
    home: &Path,
) -> Result<(Ollama, Probe), Failure> {
    let address = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .map_err(|_| Failure::Process)?;
    let models = home.join("models");
    paths
        .ensure_private_dir(home)
        .map_err(|_| Failure::Storage)?;
    paths
        .ensure_private_dir(&models)
        .map_err(|_| Failure::Storage)?;
    let mut env = Environment::new();
    env.set("HOME", home.as_os_str());
    env.set("PATH", "/usr/bin:/bin");
    env.set("OLLAMA_MODELS", models.as_os_str());
    env.set("OLLAMA_HOST", address.to_string());
    env.set("OLLAMA_NO_CLOUD", "1");
    let client = Ollama::new(format!("http://{address}"));
    let mut probe = None;
    let response = &mut probe;
    let api = &client;
    supervisor
        .start(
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
