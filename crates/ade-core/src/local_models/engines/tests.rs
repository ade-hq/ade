use std::{
    ffi::OsStr,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use ade_platform::{
    BootId, DiskSpace, GpuMemory, MachineCounters, MachineLoadSource, PlatformError, ProcessSample,
    ProcessTicks, RecordedTree,
    fake::{self, FakeConfig},
};
use serde_json::json;

use super::*;
use crate::{
    local_models::Registry,
    runtime_packages::{PackagePin, vllm::MIN_GLIBC},
    wire::local_models::Placement,
};

const ALL_PRESENT: HostPrerequisites = HostPrerequisites {
    glibc: Some(MIN_GLIBC),
    amdgpu: true,
    kfd_access: true,
    render_node_access: true,
};

const PINNED: Pins = Pins {
    ollama: true,
    llama: true,
};

const PLATFORMS: [EnginePlatform; 4] = [
    EnginePlatform::LinuxX86_64,
    EnginePlatform::LinuxArm64,
    EnginePlatform::MacosArm64,
    EnginePlatform::WindowsX86_64,
];

fn readings(pins: Pins, host: HostPrerequisites) -> Readings {
    Readings {
        pins,
        host,
        ollama: Slot::empty(),
        llama: Slot::empty(),
        strata: Slot::empty(),
        vllm: Slot::empty(),
    }
}

type TableRow = (
    EngineId,
    Option<EngineBackend>,
    bool,
    EngineGpu,
    Option<EngineRefusal>,
);

fn table(rows: &[Engine]) -> Vec<TableRow> {
    rows.iter()
        .map(|row| {
            (
                row.engine,
                row.backend,
                row.cpu_fallback,
                row.gpu,
                row.refusal,
            )
        })
        .collect()
}

fn find(rows: &[Engine], engine: EngineId, backend: Option<EngineBackend>) -> &Engine {
    rows.iter()
        .find(|row| row.engine == engine && row.backend == backend)
        .unwrap()
}

fn platform(root: &Path) -> Platform {
    fake::platform(FakeConfig::new(root)).unwrap().0
}

fn slot_directory(platform: &Platform, slot: &str) -> std::path::PathBuf {
    let directory = platform.paths.dirs().data.join("runtimes").join(slot);
    fs::create_dir_all(&directory).unwrap();
    directory
}

fn package(version: &str) -> serde_json::Value {
    json!({
        "version": version,
        "sha256": vec![0_u8; 32],
        "download_bytes": 1,
        "executable": "bin/engine",
        "directory": uuid::Uuid::nil(),
    })
}

fn write_inventory(platform: &Platform, slot: &str, active: Option<&str>, staged: Option<&str>) {
    let inventory = json!({
        "active": active.map(package),
        "previous": null,
        "staged": staged.map(package),
    });
    fs::write(
        slot_directory(platform, slot).join("inventory.json"),
        inventory.to_string(),
    )
    .unwrap();
}

#[test]
fn every_platform_lists_the_rows_of_section_three_in_order_with_their_refusals() {
    use EngineBackend::{Cpu, Cuda13, Hip, Metal, Rocm, Vulkan};
    use EngineGpu::{NoGpu, VerificationPending};
    use EngineId::{LlamaServer, Ollama, Strata, Vllm};
    use EngineRefusal::{NoPackage, UnsupportedSystem};
    let expected: [(EnginePlatform, Vec<TableRow>); 4] = [
        (
            EnginePlatform::LinuxX86_64,
            vec![
                (Vllm, Some(Rocm), false, VerificationPending, None),
                (Strata, Some(Hip), false, VerificationPending, None),
                (LlamaServer, Some(Vulkan), true, VerificationPending, None),
                (Ollama, Some(Cpu), true, NoGpu, None),
            ],
        ),
        (
            EnginePlatform::LinuxArm64,
            vec![
                (Ollama, Some(Cpu), true, NoGpu, None),
                (Vllm, None, false, NoGpu, Some(UnsupportedSystem)),
                (Strata, None, false, NoGpu, Some(UnsupportedSystem)),
                (LlamaServer, None, false, NoGpu, Some(UnsupportedSystem)),
            ],
        ),
        (
            EnginePlatform::MacosArm64,
            vec![
                (
                    Vllm,
                    Some(Metal),
                    false,
                    VerificationPending,
                    Some(NoPackage),
                ),
                (Strata, Some(Metal), false, VerificationPending, None),
                (LlamaServer, Some(Metal), true, VerificationPending, None),
                (Ollama, Some(Metal), true, VerificationPending, None),
            ],
        ),
        (
            EnginePlatform::WindowsX86_64,
            vec![
                (Vllm, None, false, NoGpu, Some(UnsupportedSystem)),
                (Strata, Some(Hip), false, VerificationPending, None),
                (
                    Strata,
                    Some(Cuda13),
                    false,
                    VerificationPending,
                    Some(NoPackage),
                ),
                (LlamaServer, Some(Cpu), true, NoGpu, None),
                (Ollama, Some(Cpu), true, NoGpu, None),
            ],
        ),
    ];
    for (platform, rows) in expected {
        let built = super::rows(platform, &readings(PINNED, ALL_PRESENT));
        assert_eq!(table(&built), rows, "{platform:?}");
        assert!(built.iter().all(|row| row.platform == platform));
        assert!(built.iter().all(|row| {
            row.install == EngineInstall::NotInstalled
                && row.version.is_none()
                && row.process == EngineProcess::Stopped
        }));
    }
}

#[test]
fn a_managed_runtime_without_a_pin_for_the_host_has_no_package() {
    let unpinned = Pins {
        ollama: false,
        llama: false,
    };
    for platform in PLATFORMS {
        let rows = super::rows(platform, &readings(unpinned, ALL_PRESENT));
        for row in rows
            .iter()
            .filter(|row| matches!(row.engine, EngineId::Ollama | EngineId::LlamaServer))
        {
            let expected = if row.backend.is_some() {
                EngineRefusal::NoPackage
            } else {
                EngineRefusal::UnsupportedSystem
            };
            assert_eq!(row.refusal, Some(expected), "{platform:?} {row:?}");
        }
    }
}

#[test]
fn the_snapshot_carries_the_host_rows_of_section_three_and_no_row_lacks_an_adapter() {
    let root = tempfile::tempdir().unwrap();
    let registry = Registry::new(&platform(root.path()));
    let view = registry.view();
    let pins = Pins {
        ollama: registry.managed.is_some(),
        llama: registry.llama.is_some(),
    };
    let host = host_prerequisites(ade_platform::rocm_host());
    let expected = host_platform()
        .map(|platform| super::rows(platform, &readings(pins, host)))
        .unwrap_or_default();
    assert_eq!(view.engines, expected);
    assert_eq!(view.engines.is_empty(), host_platform().is_none());
    assert!(view.engines.iter().all(|row| {
        row.refusal != Some(EngineRefusal::NoAdapter) && row.gpu != EngineGpu::Verified
    }));
    assert!(view.devices.is_empty());
}

#[test]
fn each_missing_vllm_rocm_prerequisite_refuses_the_vllm_row_in_order() {
    let cases = [
        (
            HostPrerequisites {
                glibc: None,
                ..ALL_PRESENT
            },
            Some(EngineRefusal::IncompatibleGlibc),
        ),
        (
            HostPrerequisites {
                glibc: Some((2, 34)),
                amdgpu: false,
                ..ALL_PRESENT
            },
            Some(EngineRefusal::IncompatibleGlibc),
        ),
        (
            HostPrerequisites {
                amdgpu: false,
                kfd_access: false,
                ..ALL_PRESENT
            },
            Some(EngineRefusal::AmdgpuUnavailable),
        ),
        (
            HostPrerequisites {
                kfd_access: false,
                render_node_access: false,
                ..ALL_PRESENT
            },
            Some(EngineRefusal::KfdAccess),
        ),
        (
            HostPrerequisites {
                render_node_access: false,
                ..ALL_PRESENT
            },
            Some(EngineRefusal::RenderNodeAccess),
        ),
        (ALL_PRESENT, None),
    ];
    let present = super::rows(EnginePlatform::LinuxX86_64, &readings(PINNED, ALL_PRESENT));
    for (host, refusal) in cases {
        let rows = super::rows(EnginePlatform::LinuxX86_64, &readings(PINNED, host));
        let vllm = find(&rows, EngineId::Vllm, Some(EngineBackend::Rocm));
        assert_eq!(vllm.refusal, refusal, "{host:?}");
        let hip = find(&rows, EngineId::Strata, Some(EngineBackend::Hip));
        let expected_hip = if !host.amdgpu {
            Some(EngineRefusal::AmdgpuUnavailable)
        } else if !host.kfd_access {
            Some(EngineRefusal::KfdAccess)
        } else {
            None
        };
        assert_eq!(hip.refusal, expected_hip, "{host:?}");
        assert_eq!(rows[2..], present[2..], "{host:?}");
        for platform in [
            EnginePlatform::LinuxArm64,
            EnginePlatform::MacosArm64,
            EnginePlatform::WindowsX86_64,
        ] {
            assert_eq!(
                super::rows(platform, &readings(PINNED, host)),
                super::rows(platform, &readings(PINNED, ALL_PRESENT)),
                "{platform:?} {host:?}"
            );
        }
    }
}

#[test]
fn strata_and_vllm_rows_show_the_install_state_of_their_slot() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let engines = Engines::new(&platform);
    let row = |engines: &Engines, host: HostPrerequisites| {
        let readings = Readings {
            vllm: engines.vllm(),
            strata: engines.strata(),
            ..readings(PINNED, host)
        };
        super::rows(EnginePlatform::LinuxX86_64, &readings)
    };

    let rows = row(&engines, ALL_PRESENT);
    for engine in [EngineId::Vllm, EngineId::Strata] {
        let row = rows.iter().find(|row| row.engine == engine).unwrap();
        assert_eq!(row.install, EngineInstall::NotInstalled);
        assert_eq!(row.version, None);
        assert_eq!(row.process, EngineProcess::Stopped);
        assert_eq!(row.failure, None);
        assert_eq!(row.placement, None);
    }

    write_inventory(&platform, "vllm", None, Some("0.34.0"));
    write_inventory(&platform, "strata", Some("1.2.0"), Some("1.3.0"));
    let rows = row(&engines, ALL_PRESENT);
    let vllm = find(&rows, EngineId::Vllm, Some(EngineBackend::Rocm));
    assert_eq!(vllm.install, EngineInstall::Staged);
    assert_eq!(vllm.version, None);
    let strata = find(&rows, EngineId::Strata, Some(EngineBackend::Hip));
    assert_eq!(strata.install, EngineInstall::Installed);
    assert_eq!(strata.version.as_deref(), Some("1.2.0"));
    assert_eq!(strata.process, EngineProcess::Stopped);

    // A row that the host refuses still shows what an earlier core installed (11.1).
    write_inventory(&platform, "vllm", Some("0.34.0"), None);
    let rows = row(
        &engines,
        HostPrerequisites {
            amdgpu: false,
            ..ALL_PRESENT
        },
    );
    let vllm = find(&rows, EngineId::Vllm, Some(EngineBackend::Rocm));
    assert_eq!(vllm.refusal, Some(EngineRefusal::AmdgpuUnavailable));
    assert_eq!(vllm.install, EngineInstall::Installed);
    assert_eq!(vllm.version.as_deref(), Some("0.34.0"));
    assert_eq!(vllm.process, EngineProcess::Stopped);
}

#[test]
fn an_unreadable_inventory_shows_nothing_installed_and_its_failure() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    fs::write(
        slot_directory(&platform, "vllm").join("inventory.json"),
        "not an inventory",
    )
    .unwrap();
    let readings = Readings {
        vllm: Engines::new(&platform).vllm(),
        ..readings(PINNED, ALL_PRESENT)
    };
    let rows = super::rows(EnginePlatform::LinuxX86_64, &readings);
    let vllm = find(&rows, EngineId::Vllm, Some(EngineBackend::Rocm));
    assert_eq!(vllm.install, EngineInstall::NotInstalled);
    assert_eq!(vllm.version, None);
    assert_eq!(vllm.failure, Some(Failure::Storage.into()));
}

#[test]
fn the_vllm_row_requests_the_placement_of_its_saved_profile_and_no_effective_one() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let profile = json!({
        "schema_version": 1,
        "model": "reviewed-model",
        "model_directory": root.path(),
        "placement": {"devices": ["pci:0000:03:00.0"], "tensor_parallel": 1},
    });
    fs::write(
        slot_directory(&platform, "vllm").join("profile.json"),
        profile.to_string(),
    )
    .unwrap();
    let readings = Readings {
        vllm: Engines::new(&platform).vllm(),
        strata: Engines::new(&platform).strata(),
        ..readings(PINNED, ALL_PRESENT)
    };
    let rows = super::rows(EnginePlatform::LinuxX86_64, &readings);
    let vllm = find(&rows, EngineId::Vllm, Some(EngineBackend::Rocm));
    assert_eq!(
        vllm.placement,
        Some(EnginePlacement {
            requested: Some(Placement {
                devices: vec!["pci:0000:03:00.0".into()],
                tensor_parallel: Some(1),
            }),
            effective: None,
            refusal: None,
        })
    );
    let strata = find(&rows, EngineId::Strata, Some(EngineBackend::Hip));
    assert_eq!(strata.placement, None);
}

#[test]
fn the_second_strata_backend_on_windows_stays_not_installed_while_the_first_has_the_slot() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    write_inventory(&platform, "strata", Some("1.2.0"), None);
    let readings = Readings {
        strata: Engines::new(&platform).strata(),
        ..readings(PINNED, ALL_PRESENT)
    };
    let rows = super::rows(EnginePlatform::WindowsX86_64, &readings);
    let hip = find(&rows, EngineId::Strata, Some(EngineBackend::Hip));
    assert_eq!(hip.install, EngineInstall::Installed);
    assert_eq!(hip.version.as_deref(), Some("1.2.0"));
    let cuda = find(&rows, EngineId::Strata, Some(EngineBackend::Cuda13));
    assert_eq!(cuda.refusal, Some(EngineRefusal::NoPackage));
    assert_eq!(cuda.install, EngineInstall::NotInstalled);
    assert_eq!(cuda.version, None);
    assert_eq!(cuda.process, EngineProcess::Stopped);
    // The vLLM row of Windows has no build, so it never carries the slot.
    let vllm = find(&rows, EngineId::Vllm, None);
    assert_eq!(vllm.install, EngineInstall::NotInstalled);
}

fn managed_view() -> ManagedView {
    ManagedView {
        pin_version: "0.13.0".into(),
        download_bytes: 100,
        installed_version: None,
        staged_version: None,
        staged_failed: false,
        storage_path: None,
        can_install: true,
        can_rollback: false,
        process: ProcessState::Stopped,
        transition: None,
        can_stop: false,
        install: None,
        failure: None,
    }
}

#[test]
fn ollama_and_llama_server_rows_mirror_the_managed_runtime() {
    let downloading = InstallProgress {
        phase: InstallPhase::Downloading,
        downloaded_bytes: 40,
        total_bytes: 100,
        failure: None,
    };
    let installing = ManagedView {
        installed_version: Some("0.12.0".into()),
        install: Some(downloading.clone()),
        failure: Some(Failure::Download),
        ..managed_view()
    };
    let failed = InstallProgress {
        phase: InstallPhase::Failed,
        failure: Some(Failure::DigestMismatch),
        ..downloading.clone()
    };
    let staged = ManagedView {
        staged_version: Some("0.13.0".into()),
        install: Some(failed.clone()),
        failure: Some(Failure::DigestMismatch),
        ..managed_view()
    };
    let running = ManagedView {
        installed_version: Some("0.13.0".into()),
        process: ProcessState::Running {
            version: "0.13.0".into(),
        },
        transition: Some(Transition::Stopping),
        ..managed_view()
    };
    let rows = super::rows(
        EnginePlatform::LinuxX86_64,
        &Readings {
            ollama: Slot::managed(&installing, None),
            llama: Slot::managed(&running, Some("reviewed-model".into())),
            ..readings(PINNED, ALL_PRESENT)
        },
    );
    let ollama = find(&rows, EngineId::Ollama, Some(EngineBackend::Cpu));
    assert_eq!(ollama.install, EngineInstall::Installing);
    assert_eq!(ollama.version.as_deref(), Some("0.12.0"));
    assert_eq!(ollama.progress, Some(downloading));
    assert_eq!(ollama.failure, Some(Failure::Download.into()));
    assert_eq!(ollama.transition, None);
    assert_eq!(ollama.model, None);
    let llama = find(&rows, EngineId::LlamaServer, Some(EngineBackend::Vulkan));
    assert_eq!(llama.install, EngineInstall::Installed);
    assert_eq!(llama.version.as_deref(), Some("0.13.0"));
    assert_eq!(llama.process, EngineProcess::Running);
    assert_eq!(llama.transition, Some(EngineTransition::Stopping));
    assert_eq!(llama.model.as_deref(), Some("reviewed-model"));
    assert_eq!(llama.progress, None);

    let rows = super::rows(
        EnginePlatform::MacosArm64,
        &Readings {
            ollama: Slot::managed(&staged, None),
            ..readings(PINNED, ALL_PRESENT)
        },
    );
    let ollama = find(&rows, EngineId::Ollama, Some(EngineBackend::Metal));
    assert_eq!(ollama.install, EngineInstall::Staged);
    assert_eq!(ollama.version, None);
    assert_eq!(ollama.progress, Some(failed));
    assert_eq!(ollama.failure, Some(Failure::DigestMismatch.into()));
    assert_eq!(ollama.process, EngineProcess::Stopped);
}

// The `engine` action (local-engines.md 11.2, 11.3).

/// A Strata and a vLLM name of the reviewed catalogue.
const STRATA_MODEL: &str = "Inkling-2-Mini";
const VLLM_MODEL: &str = "Apriel-Agent-26B-A4B-Preview";
/// A card that no platform reads.
const ABSENT_CARD: &str = "pci:0000:ff:00.0";
const BOUND: std::time::Duration = std::time::Duration::from_secs(60);

struct Fixture {
    root: tempfile::TempDir,
    platform: Platform,
    machine: fake::FakeHandle,
    engines: Arc<Engines>,
    runtime: Option<tokio::runtime::Runtime>,
    /// Lets the servers of `Behaviour::Held` builds answer.
    release: Arc<AtomicBool>,
}

/// The fake machine's own readings, and a disk with room, so the package store installs.
struct RoomyDisk(Arc<dyn MachineLoadSource>);

impl MachineLoadSource for RoomyDisk {
    fn read(&self, projects_root: &Path) -> Result<MachineCounters, PlatformError> {
        self.0.read(projects_root)
    }

    fn read_processes(
        &self,
        boot: &BootId,
        trees: &[RecordedTree],
        previous: Option<&ProcessTicks>,
    ) -> Result<ProcessSample, PlatformError> {
        self.0.read_processes(boot, trees, previous)
    }

    fn disk_space(&self, _: &Path) -> Result<DiskSpace, PlatformError> {
        Ok(DiskSpace {
            available_bytes: 1 << 40,
            total_bytes: 1 << 40,
        })
    }
}

impl Drop for Fixture {
    /// A failed test leaves no wait for a start that holds its adapter for ten minutes.
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl Fixture {
    fn new() -> Self {
        // The platform's runtime folder holds the short socket folders of vLLM, as
        // `$XDG_RUNTIME_DIR` does; the temporary folder of macOS is too long for them.
        let root = if host_os() == HostOs::Windows {
            tempfile::tempdir()
        } else {
            tempfile::tempdir_in("/tmp")
        }
        .unwrap();
        let (mut platform, machine) = fake::platform(FakeConfig::new(root.path())).unwrap();
        platform.machine_load = Arc::new(RoomyDisk(platform.machine_load.clone()));
        let engines = Arc::new(Engines::new(&platform));
        Self {
            root,
            platform,
            machine,
            engines,
            runtime: Some(tokio::runtime::Runtime::new().unwrap()),
            release: Arc::new(AtomicBool::new(false)),
        }
    }

    fn send(
        &self,
        host: &Host,
        engine: ServingEngine,
        backend: EngineBackend,
        command: EngineCommand,
    ) -> Result<(), Error<ErrorCode>> {
        let runtime = self.runtime.as_ref().unwrap().handle();
        self.engines
            .action(runtime, host, engine, backend, &command)
    }

    fn slot(&self, engine: ServingEngine) -> Slot {
        match engine {
            ServingEngine::Strata => self.engines.strata(),
            ServingEngine::Vllm => self.engines.vllm(),
        }
    }

    /// The slot once no command of the engine runs.
    fn settled(&self, engine: ServingEngine) -> Slot {
        let deadline = std::time::Instant::now() + BOUND;
        loop {
            let slot = self.slot(engine);
            if slot.transition.is_none() {
                return slot;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the command never ended"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// Every file and folder under the fixture's root, with the bytes of each file.
    fn files(&self) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        let mut folders = vec![self.root.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path.clone());
                    found.push((path, Vec::new()));
                } else {
                    found.push((path.clone(), fs::read(&path).unwrap_or_default()));
                }
            }
        }
        found.sort();
        found
    }

    /// The folder of `model` in the engine's slot, with a Strata run configuration.
    fn model_folder(&self, engine: ServingEngine, model: &str) {
        let folder = slot_directory(&self.platform, slot_name(engine))
            .join(MODELS)
            .join(model);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(RUN_CONFIG), "{}").unwrap();
    }

    /// An active vLLM build whose server never answers. The flags tell that it started and
    /// that it ended.
    fn silent_vllm_build(&self) -> (Arc<AtomicBool>, Arc<AtomicBool>) {
        write_inventory(&self.platform, vllm_serving::RUNTIME, Some("0.34.0"), None);
        let program = slot_directory(&self.platform, vllm_serving::RUNTIME)
            .join("packages")
            .join(uuid::Uuid::nil().to_string())
            .join("bin/engine");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(&program, "").unwrap();
        fake::set_unix_mode(&program, 0o755);
        let started = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicBool::new(false));
        let (start, end) = (started.clone(), ended.clone());
        self.machine.register_program(
            &program,
            Arc::new(move |ctx: fake::ProcCtx, _args| {
                start.store(true, Ordering::Release);
                while ctx
                    .next_event(false, std::time::Duration::from_millis(20))
                    .is_ok()
                {}
                end.store(true, Ordering::Release);
            }),
        );
        (started, ended)
    }

    /// A start of the silent build on the CPU of the test GPU profile, once its server runs.
    fn waiting_vllm_start(&self) -> Arc<AtomicBool> {
        self.engines
            .test_gpu_profile(cpu_row(ServingEngine::Vllm, EngineBackend::Rocm));
        self.model_folder(ServingEngine::Vllm, VLLM_MODEL);
        let (started, ended) = self.silent_vllm_build();
        self.send(
            &linux(ALL_PRESENT),
            ServingEngine::Vllm,
            EngineBackend::Rocm,
            start(VLLM_MODEL, Some(Vec::new())),
        )
        .unwrap();
        wait_until(|| started.load(Ordering::Acquire));
        ended
    }
}

/// How long the fake vLLM server tries to bind the port that the adapter chose.
const BIND_BOUND: Duration = Duration::from_secs(5);

/// Binds the port that the adapter chose for the fake vLLM server. The adapter finds a free
/// port, releases it and launches the server, so a test running beside it can hold that port for
/// a moment (`AddrInUse`); the bind is tried again until `BIND_BOUND`, then fails naming the port.
fn bind_again(port: u16) -> TcpListener {
    let deadline = std::time::Instant::now() + BIND_BOUND;
    loop {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
            Ok(listener) => return listener,
            Err(error) if std::time::Instant::now() >= deadline => {
                panic!("the fake vLLM server could not bind port {port}: {error}")
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + BOUND;
    while !done() {
        assert!(std::time::Instant::now() < deadline, "fixture deadline");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn linux(prerequisites: HostPrerequisites) -> Host {
    Host {
        platform: Some(EnginePlatform::LinuxX86_64),
        pins: PINNED,
        prerequisites,
    }
}

fn start(model: &str, devices: Option<Vec<&str>>) -> EngineCommand {
    EngineCommand::Start {
        model: model.into(),
        placement: devices.map(|devices| Placement {
            tensor_parallel: (!devices.is_empty()).then_some(1),
            devices: devices.into_iter().map(str::to_owned).collect(),
        }),
        retry_failed: false,
    }
}

fn cpu_row(engine: ServingEngine, backend: EngineBackend) -> TestRow {
    TestRow {
        engine,
        backend,
        cpu_fallback: true,
    }
}

fn refused(result: Result<(), Error<ErrorCode>>) -> (ErrorCode, String, serde_json::Value) {
    let error = result.unwrap_err();
    (
        error.code,
        error.message,
        serde_json::Value::Object(error.details),
    )
}

/// What a refusal must leave alone besides the files: the row's failure and transition.
fn untouched(slot: &Slot) {
    assert_eq!(slot.failure, None);
    assert_eq!(slot.transition, None);
    assert_eq!(slot.progress, None);
    assert_eq!(slot.model, None);
}

#[test]
fn an_engine_and_backend_without_a_row_here_are_unsupported_and_change_nothing() {
    let fixture = Fixture::new();
    let files = fixture.files();
    let (code, _, details) = refused(fixture.send(
        &linux(ALL_PRESENT),
        ServingEngine::Vllm,
        EngineBackend::Cuda13,
        start(VLLM_MODEL, Some(Vec::new())),
    ));
    assert_eq!(code, ErrorCode::Unsupported);
    assert_eq!(
        details,
        json!({"what": "local_engine", "engine": "vllm", "backend": "cuda13"})
    );
    untouched(&fixture.slot(ServingEngine::Vllm));
    assert_eq!(fixture.files(), files);
}

#[test]
fn a_refused_row_answers_with_its_refusal_and_changes_nothing() {
    let fixture = Fixture::new();
    let host = linux(HostPrerequisites {
        amdgpu: false,
        ..ALL_PRESENT
    });
    let files = fixture.files();
    for command in [EngineCommand::Install, start(VLLM_MODEL, Some(Vec::new()))] {
        let (code, _, details) =
            refused(fixture.send(&host, ServingEngine::Vllm, EngineBackend::Rocm, command));
        assert_eq!(code, ErrorCode::Unsupported);
        assert_eq!(
            details,
            json!({
                "what": "local_engine",
                "engine": "vllm",
                "backend": "rocm",
                "refusal": "amdgpu_unavailable",
            })
        );
    }
    untouched(&fixture.slot(ServingEngine::Vllm));
    assert_eq!(fixture.files(), files);
}

#[test]
fn an_unverified_strata_row_accepts_install_start_and_rollback() {
    let fixture = Fixture::new();
    let engine = ServingEngine::Strata;
    let host = linux(ALL_PRESENT);
    let send = |command| fixture.send(&host, engine, EngineBackend::Hip, command);
    // Hold the package lock so the installer cannot make a network request.
    let lock =
        fs::File::create(slot_directory(&fixture.platform, strata::RUNTIME).join("lock")).unwrap();
    lock.try_lock().unwrap();
    send(EngineCommand::Install).unwrap();
    assert_eq!(fixture.slot(engine).failure, Some(Failure::Busy.into()));
    drop(lock);

    fixture.model_folder(engine, STRATA_MODEL);
    fixture.engines.test_cards(vec![radeon(None)]);
    let active = fixture.build(engine, "2.0.0", 1, Behaviour::Ready);
    let previous = fixture.build(engine, "1.0.0", 2, Behaviour::Ready);
    fixture.write_builds(engine, Some(&active), Some(&previous), None);
    for (devices, reason) in [
        (vec![], "no_cpu_path"),
        (vec![ABSENT_CARD], "unknown_device"),
    ] {
        let (code, _, details) = refused(send(start(STRATA_MODEL, Some(devices))));
        assert_eq!(code, ErrorCode::InvalidArgument);
        assert_eq!(details["refusal"], reason);
    }
    assert_eq!(active.launches(), 0);
    send(start(STRATA_MODEL, None)).unwrap();
    let slot = fixture.settled(engine);
    assert_eq!(slot.process, EngineProcess::Running);
    assert_eq!(slot.failure, None);
    send(EngineCommand::Rollback).unwrap();
    let slot = fixture.settled(engine);
    assert_eq!(slot.process, EngineProcess::Running);
    assert_eq!(slot.failure, None);
    assert_eq!(slot.version.as_deref(), Some("1.0.0"));
    assert_eq!((active.launches(), previous.launches()), (1, 1));
}

#[test]
fn a_missing_hip_driver_refuses_install_and_start_before_the_store_changes() {
    let fixture = Fixture::new();
    let files = fixture.files();
    for (host, reason) in [
        (
            HostPrerequisites {
                amdgpu: false,
                ..ALL_PRESENT
            },
            "amdgpu_unavailable",
        ),
        (
            HostPrerequisites {
                kfd_access: false,
                ..ALL_PRESENT
            },
            "kfd_access",
        ),
    ] {
        for command in [EngineCommand::Install, start(STRATA_MODEL, None)] {
            let (code, _, details) = refused(fixture.send(
                &linux(host),
                ServingEngine::Strata,
                EngineBackend::Hip,
                command,
            ));
            assert_eq!(code, ErrorCode::Unsupported);
            assert_eq!(details["refusal"], reason);
        }
    }
    assert_eq!(fixture.files(), files);
}

#[test]
fn vllm_refuses_install_on_a_chip_that_the_list_does_not_cover() {
    let fixture = Fixture::new();
    fixture
        .engines
        .test_vllm_cards(FileList::pinned().unwrap(), &["gfx1030"]);
    let files = fixture.files();
    let (code, _, details) = refused(fixture.send(
        &linux(ALL_PRESENT),
        ServingEngine::Vllm,
        EngineBackend::Rocm,
        EngineCommand::Install,
    ));
    assert_eq!(code, ErrorCode::Unsupported);
    assert_eq!(
        details,
        json!({"what": "local_engine", "engine": "vllm", "backend": "rocm", "refusal":"unsupported_card"})
    );
    assert_eq!(
        vllm_row(fixture.slot(ServingEngine::Vllm)).refusal,
        Some(EngineRefusal::UnsupportedCard)
    );
    assert_eq!(fixture.files(), files);
}

/// The sizes of the pinned files that cards of `chip` take, added up from the lock file itself:
/// every card's files for no chip.
fn pinned_sizes(chip: Option<&str>) -> EngineDownload {
    let lock: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../scripts/ci/vllm/wheel-lock.json"
    ))
    .unwrap();
    let taken = |file: &&serde_json::Value| {
        chip.is_none_or(|chip| {
            file["chips"]
                .as_array()
                .is_none_or(|chips| chips.iter().any(|named| named == chip))
        })
    };
    let files: Vec<_> = lock["wheels"]
        .as_array()
        .unwrap()
        .iter()
        .filter(taken)
        .chain([&lock["standalone_python"]])
        .collect();
    let sum = |key: &str| -> u64 { files.iter().filter_map(|file| file[key].as_u64()).sum() };
    EngineDownload {
        download_bytes: sum("bytes"),
        installed_bytes: sum("installed_bytes"),
    }
}

#[test]
fn an_unknown_chip_is_offered_the_whole_list_and_its_numbers() {
    let fixture = Fixture::new();
    fixture
        .engines
        .test_vllm_cards(FileList::pinned().unwrap(), &[]);
    let row = vllm_row(fixture.slot(ServingEngine::Vllm));
    assert_eq!(row.refusal, None);
    assert_eq!(row.download, Some(pinned_sizes(None)));
}

#[test]
fn a_covered_chip_is_offered_its_own_files() {
    let fixture = Fixture::new();
    fixture
        .engines
        .test_vllm_cards(FileList::pinned().unwrap(), &["gfx1030", "gfx1100"]);
    let row = vllm_row(fixture.slot(ServingEngine::Vllm));
    assert_eq!(row.refusal, None);
    assert_eq!(row.download, Some(pinned_sizes(Some("gfx1100"))));
    assert_ne!(row.download, Some(pinned_sizes(None)));
}

#[test]
fn a_build_that_is_there_is_not_judged_by_the_list() {
    let fixture = Fixture::new();
    fixture
        .engines
        .test_vllm_cards(FileList::pinned().unwrap(), &["gfx1030"]);
    write_inventory(
        &fixture.platform,
        vllm_serving::RUNTIME,
        Some("0.34.0"),
        None,
    );
    let row = vllm_row(fixture.slot(ServingEngine::Vllm));
    assert_eq!((row.refusal, row.download), (None, None));

    // Nor is Install offered for it, so no size comes on a card that the list covers.
    fixture
        .engines
        .test_vllm_cards(FileList::pinned().unwrap(), &["gfx1100"]);
    let row = vllm_row(fixture.slot(ServingEngine::Vllm));
    assert_eq!(
        (row.install, row.download),
        (EngineInstall::Installed, None)
    );
}

#[test]
fn an_install_that_the_end_of_core_cut_leaves_the_vllm_row_offering_install() {
    let fixture = Fixture::new();
    fixture
        .engines
        .test_vllm_cards(FileList::pinned().unwrap(), &[]);
    // What a core that was killed while unpacking leaves; the install's own case kills one.
    let slot = slot_directory(&fixture.platform, vllm_serving::RUNTIME);
    for (path, body) in [
        ("stage/unpacked/python/bin/python3.12", "half"),
        ("downloads/python.tar.gz", "kept"),
    ] {
        let path = slot.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    let row = vllm_row(fixture.slot(ServingEngine::Vllm));
    assert_eq!(row.install, EngineInstall::NotInstalled);
    assert_eq!((row.refusal, row.failure), (None, None));
    assert_eq!(row.download, Some(pinned_sizes(None)));
}

#[test]
fn a_placement_that_core_refuses_names_the_given_or_the_saved_one() {
    let fixture = Fixture::new();
    fixture.engines.test_cards(Vec::new());
    fixture.engines.test_gpu_profile(TestRow {
        engine: ServingEngine::Vllm,
        backend: EngineBackend::Rocm,
        cpu_fallback: false,
    });
    fixture.model_folder(ServingEngine::Vllm, VLLM_MODEL);
    let files = fixture.files();
    let send = |command| {
        refused(fixture.send(
            &linux(ALL_PRESENT),
            ServingEngine::Vllm,
            EngineBackend::Rocm,
            command,
        ))
    };
    let (code, _, details) = send(start(VLLM_MODEL, Some(vec![ABSENT_CARD])));
    assert_eq!(code, ErrorCode::InvalidArgument);
    assert_eq!(
        details,
        json!({
            "pointer": "/command/placement",
            "what": "placement",
            "engine": "vllm",
            "backend": "rocm",
            "refusal": "unknown_device",
        })
    );
    // Without a saved profile the saved placement lists no devices, and the row has no CPU path.
    let (code, _, details) = send(start(VLLM_MODEL, None));
    assert_eq!(code, ErrorCode::InvalidArgument);
    assert_eq!(
        details,
        json!({
            "pointer": "/command",
            "what": "placement",
            "engine": "vllm",
            "backend": "rocm",
            "refusal": "no_cpu_path",
        })
    );
    untouched(&fixture.slot(ServingEngine::Vllm));
    assert_eq!(fixture.files(), files);
}

#[test]
fn a_model_that_the_adapter_cannot_use_is_an_argument_error_and_changes_nothing() {
    let fixture = Fixture::new();
    for engine in ENGINES {
        fixture
            .engines
            .test_gpu_profile(cpu_row(engine, EngineBackend::Rocm));
    }
    // A name that the engine does not serve has a folder in the engine's slot, so only its name
    // refuses it.
    fixture.model_folder(ServingEngine::Vllm, STRATA_MODEL);
    fixture.model_folder(ServingEngine::Strata, VLLM_MODEL);
    let files = fixture.files();
    let refusal = |pointer: &str, engine: &str| json!({"pointer": pointer, "what": "model", "engine": engine, "backend": "rocm"});
    for (engine, command, details) in [
        // A name that the engine does not serve.
        (
            ServingEngine::Vllm,
            start(STRATA_MODEL, Some(Vec::new())),
            refusal("/command/model", "vllm"),
        ),
        (
            ServingEngine::Strata,
            start(VLLM_MODEL, Some(Vec::new())),
            refusal("/command/model", "strata"),
        ),
        // A reviewed name without its folder.
        (
            ServingEngine::Vllm,
            start(VLLM_MODEL, Some(Vec::new())),
            refusal("/command/model", "vllm"),
        ),
        (
            ServingEngine::Strata,
            start(STRATA_MODEL, Some(Vec::new())),
            refusal("/command/model", "strata"),
        ),
        // A rollback without a saved profile names no model.
        (
            ServingEngine::Vllm,
            EngineCommand::Rollback,
            refusal("/command", "vllm"),
        ),
    ] {
        let (code, _, found) =
            refused(fixture.send(&linux(ALL_PRESENT), engine, EngineBackend::Rocm, command));
        assert_eq!(code, ErrorCode::InvalidArgument);
        assert_eq!(found, details);
        untouched(&fixture.slot(engine));
    }
    assert_eq!(fixture.files(), files);
    // The same reviewed names pass once their folders exist: only the folder refused them.
    for engine in ENGINES {
        fixture.model_folder(engine, model(engine));
        fixture
            .send(
                &linux(ALL_PRESENT),
                engine,
                EngineBackend::Rocm,
                start_on_cpu(model(engine)),
            )
            .unwrap();
        fixture.settled(engine);
    }
}

#[test]
fn stop_and_cancel_install_with_nothing_running_change_nothing() {
    let fixture = Fixture::new();
    // Both rows refuse starts without the amdgpu driver.
    let refusing = linux(HostPrerequisites {
        amdgpu: false,
        ..ALL_PRESENT
    });
    for (engine, backend) in [
        (ServingEngine::Vllm, EngineBackend::Rocm),
        (ServingEngine::Strata, EngineBackend::Hip),
    ] {
        fixture
            .send(&refusing, engine, backend, EngineCommand::Stop)
            .unwrap();
        let slot = fixture.settled(engine);
        assert_eq!(slot.failure, None);
        assert_eq!(slot.process, EngineProcess::Stopped);
        let files = fixture.files();
        fixture
            .send(&refusing, engine, backend, EngineCommand::CancelInstall)
            .unwrap();
        untouched(&fixture.slot(engine));
        assert_eq!(fixture.files(), files);
    }
}

#[test]
fn stop_and_cancel_install_pass_the_refusing_steps_and_reach_the_adapter() {
    // A row that the host refuses (step 2) and a row without GPU evidence (step 3).
    let refusing = linux(HostPrerequisites {
        amdgpu: false,
        ..ALL_PRESENT
    });
    for (engine, backend) in [
        (ServingEngine::Vllm, EngineBackend::Rocm),
        (ServingEngine::Strata, EngineBackend::Hip),
    ] {
        let fixture = Fixture::serving(engine);
        // Without the test GPU profile the host's own rows answer, and they refuse.
        let host_rows = || fixture.engines.test_rows.lock().unwrap().clear();
        let build = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
        fixture.write_builds(engine, Some(&build), None, None);

        // An install whose download stalls halfway, as the row's install holds it.
        let install = fixture.store_install(engine, "2.0.0", false);
        wait_until(|| install.progress().downloaded_bytes > 0);
        fixture.engines.served_activity(engine).install = Some(install.clone());
        assert_eq!(fixture.slot(engine).install, EngineInstall::Installing);
        host_rows();
        assert_eq!(
            refused(fixture.send(&refusing, engine, backend, start_on_cpu(model(engine)))).0,
            ErrorCode::Unsupported
        );
        fixture
            .send(&refusing, engine, backend, EngineCommand::CancelInstall)
            .unwrap();
        wait_until(|| install.progress().phase == InstallPhase::Cancelled);
        assert_eq!(
            fixture.slot(engine).failure,
            Some(EngineFailure::from(Failure::Cancelled))
        );

        fixture
            .engines
            .test_gpu_profile(cpu_row(engine, EngineBackend::Rocm));
        let slot = fixture.command(engine, start_on_cpu(model(engine)));
        assert_eq!(slot.process, EngineProcess::Running);
        host_rows();
        fixture
            .send(&refusing, engine, backend, EngineCommand::Stop)
            .unwrap();
        let slot = fixture.settled(engine);
        assert_eq!(slot.failure, None);
        assert_eq!(slot.process, EngineProcess::Stopped);
        assert_eq!(slot.model, None);
        assert_eq!(build.launches(), 1);
    }
}

#[test]
fn on_the_test_profile_a_start_reaches_the_strata_bridge_and_vllm_serving() {
    let fixture = Fixture::new();
    for (engine, model) in [
        (ServingEngine::Strata, STRATA_MODEL),
        (ServingEngine::Vllm, VLLM_MODEL),
    ] {
        fixture
            .engines
            .test_gpu_profile(cpu_row(engine, EngineBackend::Rocm));
        fixture.model_folder(engine, model);
        fixture
            .send(
                &linux(ALL_PRESENT),
                engine,
                EngineBackend::Rocm,
                start(model, Some(Vec::new())),
            )
            .unwrap();
        // The slot has no build, which only the adapter finds out (11.3, `runtime`).
        let slot = fixture.settled(engine);
        assert_eq!(slot.failure, Some(Failure::PackageMissing.into()));
        assert_eq!(slot.process, EngineProcess::Stopped);
        assert_eq!(slot.model, None);
    }
}

#[test]
fn a_snapshot_answers_at_once_while_a_start_waits_for_readiness_and_stop_ends_that_start() {
    let fixture = Fixture::new();
    let ended = fixture.waiting_vllm_start();
    // The start holds the adapter while its server does not answer.
    assert!(fixture.engines.vllm.adapter.try_lock().is_err());
    let (sender, receiver) = std::sync::mpsc::channel();
    let engines = fixture.engines.clone();
    std::thread::spawn(move || sender.send(engines.vllm()).unwrap());
    let slot = receiver
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the snapshot waited for the start");
    assert_eq!(slot.transition, Some(EngineTransition::Starting));
    assert_eq!(slot.model.as_deref(), Some(VLLM_MODEL));
    assert_eq!(slot.failure, None);

    fixture
        .send(
            &linux(ALL_PRESENT),
            ServingEngine::Vllm,
            EngineBackend::Rocm,
            EngineCommand::Stop,
        )
        .unwrap();
    let slot = fixture.settled(ServingEngine::Vllm);
    assert_eq!(slot.failure, None);
    assert_eq!(slot.process, EngineProcess::Stopped);
    assert_eq!(slot.model, None);
    wait_until(|| ended.load(Ordering::Acquire));
}

#[test]
fn a_second_command_while_a_start_waits_is_busy_and_changes_nothing() {
    let fixture = Fixture::new();
    let ended = fixture.waiting_vllm_start();
    for command in [EngineCommand::Install, start(VLLM_MODEL, Some(Vec::new()))] {
        let (code, _, _) = refused(fixture.send(
            &linux(ALL_PRESENT),
            ServingEngine::Vllm,
            EngineBackend::Rocm,
            command,
        ));
        assert_eq!(code, ErrorCode::Conflict);
    }
    // Read beside the adapter, which the waiting start holds.
    let activity = fixture.engines.vllm.activity();
    assert_eq!(activity.transition, Some(EngineTransition::Starting));
    assert!(activity.install.is_none());
    drop(activity);
    fixture
        .send(
            &linux(ALL_PRESENT),
            ServingEngine::Vllm,
            EngineBackend::Rocm,
            EngineCommand::Stop,
        )
        .unwrap();
    fixture.settled(ServingEngine::Vllm);
    wait_until(|| ended.load(Ordering::Acquire));
}

/// How the server of a fake build behaves once it is launched.
#[derive(Clone, Copy, PartialEq)]
enum Behaviour {
    /// Answers the readiness check of its adapter.
    Ready,
    /// Ends at once, so its launch fails with `readiness`.
    Fails,
    /// Runs and never answers.
    Silent,
    /// Answers as `Ready` does once the fixture's `release` is set, as a server that loads.
    Held,
}

/// A fake build in its slot: its entry of the inventory and how many servers it started.
struct Build {
    package: serde_json::Value,
    launches: Arc<AtomicUsize>,
}

impl Build {
    fn launches(&self) -> usize {
        self.launches.load(Ordering::Acquire)
    }
}

/// The catalogue name that each engine starts in these cases.
fn model(engine: ServingEngine) -> &'static str {
    match engine {
        ServingEngine::Strata => STRATA_MODEL,
        ServingEngine::Vllm => VLLM_MODEL,
    }
}

const ENGINES: [ServingEngine; 2] = [ServingEngine::Strata, ServingEngine::Vllm];
/// A second vLLM name of the reviewed catalogue.
const OTHER_VLLM_MODEL: &str = "gpt-oss-20b";
/// The state that the fake Strata host publishes for its management requests.
const INSTANCE: &str = "instance.json";
const TICK: Duration = Duration::from_millis(10);

/// An empty file that the platform runs.
fn runnable(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "").unwrap();
    fake::set_unix_mode(path, 0o755);
}

fn argument<'a>(args: &'a [String], flag: &str) -> &'a str {
    let index = args.iter().position(|arg| arg == flag).unwrap();
    &args[index + 1]
}

/// Answers one HTTP request with `body`.
fn answer(socket: TcpStream, body: &str) -> std::io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(socket);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
    }
    let mut socket = reader.into_inner();
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Runs until the process is stopped, and answers every request on `listener` with `body`.
fn serve(ctx: &fake::ProcCtx, listener: Option<&TcpListener>, body: &str) {
    if let Some(listener) = listener {
        listener.set_nonblocking(true).unwrap();
    }
    while ctx.next_event(false, TICK).is_ok() {
        while let Some(Ok((socket, _))) = listener.map(TcpListener::accept) {
            // The client may leave at any point of a request.
            let _ = answer(socket, body);
        }
    }
}

/// Waits until `release` is set; false once the process is stopped first.
fn held(ctx: &fake::ProcCtx, release: &AtomicBool) -> bool {
    while !release.load(Ordering::Acquire) {
        if ctx.next_event(false, TICK).is_err() {
            return false;
        }
    }
    true
}

/// A build archive with the empty program `bin/engine` that the fake builds run.
fn build_archive() -> Vec<u8> {
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = tar::Builder::new(gzip);
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o755);
    header.set_size(0);
    builder
        .append_data(&mut header, "bin/engine", std::io::empty())
        .unwrap();
    let mut gzip = builder.into_inner().unwrap();
    gzip.flush().unwrap();
    gzip.finish().unwrap()
}

/// A loopback download of `archive`. With `whole` false it sends only the first half and then
/// holds the transfer until the client leaves.
fn archive_download(archive: Vec<u8>, whole: bool) -> url::Url {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/build.tar.gz", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    std::thread::spawn(move || {
        let (socket, _) = listener.accept()?;
        let mut reader = BufReader::new(socket);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                break;
            }
        }
        let mut socket = reader.into_inner();
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: application/gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            archive.len()
        )?;
        if whole {
            return socket.write_all(&archive);
        }
        socket.write_all(&archive[..archive.len() / 2])?;
        socket.flush()?;
        // Ends once the client closes the transfer.
        let _ = socket.read(&mut [0_u8; 1]);
        Ok::<_, std::io::Error>(())
    });
    url
}

fn strata_runtime(ctx: &fake::ProcCtx) -> std::path::PathBuf {
    ctx.environment()
        .get(OsStr::new("STRATA_RUNTIME_DIR"))
        .unwrap()
        .into()
}

/// One management request of the Strata bridge: the plan of a start and the host's status.
fn strata_management(ctx: &fake::ProcCtx, engine: &Path) {
    let mut request = Vec::new();
    while let Ok(event) = ctx.next_event(true, TICK) {
        match event {
            fake::Event::Input(bytes) => request.extend(bytes),
            fake::Event::Eof => break,
            _ => {}
        }
    }
    let request: serde_json::Value = serde_json::from_slice(&request).unwrap_or_default();
    let mut reply = match request["action"].as_str() {
        // The bridge takes only a plan whose revision and source digest are lowercase hex.
        Some("runtime.start.plan") => json!({"ok": true, "plan": {
            "launch": {"profile_revision": "0123456789abcdef", "engine_exe": engine},
            "source_sha256": "ab".repeat(32),
        }}),
        Some("runtime.status") => fs::read(strata_runtime(ctx).join(INSTANCE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| json!({"ok": true, "state": "stopped"})),
        // A stop that the bridge cannot plan stops the host's tree.
        _ => json!({"ok": false, "error": "unsupported"}),
    };
    reply["schema_version"] = json!(1);
    let _ = ctx.write_out(reply.to_string().as_bytes());
}

/// The Strata host of a ready build: it publishes an attested instance and answers telemetry.
fn strata_host(ctx: &fake::ProcCtx) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let instance = uuid::Uuid::now_v7().simple().to_string();
    let status = json!({
        "ok": true,
        "state": "ready",
        "instance_id": instance,
        "api_url": format!("http://{}", listener.local_addr().unwrap()),
        "api_identity_verified": true,
        "launch_attested": true,
    });
    let runtime = strata_runtime(ctx);
    let next = runtime.join("instance.next");
    fs::write(&next, status.to_string()).unwrap();
    fs::rename(next, runtime.join(INSTANCE)).unwrap();
    let body = json!({
        "schema_version": 1,
        "instance": {"id": instance, "state": "ready"},
        "model": {"id": "fake", "loaded": true},
        "devices": [],
    })
    .to_string();
    serve(ctx, Some(&listener), &body);
}

impl Fixture {
    /// A fixture whose test GPU profile has the CPU row of `engine`, with its model's folder.
    fn serving(engine: ServingEngine) -> Self {
        let fixture = Self::new();
        fixture
            .engines
            .test_gpu_profile(cpu_row(engine, EngineBackend::Rocm));
        fixture.model_folder(engine, model(engine));
        fixture
    }

    fn package_folder(&self, engine: ServingEngine, directory: u128) -> std::path::PathBuf {
        slot_directory(&self.platform, slot_name(engine))
            .join("packages")
            .join(uuid::Uuid::from_u128(directory).to_string())
    }

    fn build(
        &self,
        engine: ServingEngine,
        version: &str,
        directory: u128,
        behaviour: Behaviour,
    ) -> Build {
        match engine {
            ServingEngine::Strata => self.strata_build(version, directory, behaviour),
            ServingEngine::Vllm => self.vllm_build(version, directory, behaviour),
        }
    }

    /// A vLLM build whose server serves the name it is given on its port.
    fn vllm_build(&self, version: &str, directory: u128, behaviour: Behaviour) -> Build {
        self.vllm_build_reporting(version, directory, behaviour, 4096)
    }

    /// A vLLM build whose server reports `context` as the `max_model_len` of the name it serves.
    fn vllm_build_reporting(
        &self,
        version: &str,
        directory: u128,
        behaviour: Behaviour,
        context: u64,
    ) -> Build {
        let program = self
            .package_folder(ServingEngine::Vllm, directory)
            .join("bin/engine");
        runnable(&program);
        let launches = Arc::new(AtomicUsize::new(0));
        let counted = launches.clone();
        let release = self.release.clone();
        self.machine.register_program(
            &program,
            Arc::new(move |ctx: fake::ProcCtx, args: Vec<String>| {
                counted.fetch_add(1, Ordering::AcqRel);
                if behaviour == Behaviour::Fails
                    || (behaviour == Behaviour::Held && !held(&ctx, &release))
                {
                    return;
                }
                let listener = matches!(behaviour, Behaviour::Ready | Behaviour::Held).then(|| {
                    let port: u16 = argument(&args, "--port").parse().unwrap();
                    bind_again(port)
                });
                let body = json!({"object": "list", "data": [{
                    "id": argument(&args, "--served-model-name"),
                    "max_model_len": context,
                }]})
                .to_string();
                serve(&ctx, listener.as_ref(), &body);
            }),
        );
        Build {
            package: json!({
                "version": version,
                "sha256": vec![0_u8; 32],
                "download_bytes": 1,
                "executable": "bin/engine",
                "directory": uuid::Uuid::from_u128(directory),
            }),
            launches,
        }
    }

    /// A Strata tuple with the files that the store checks, whose interpreter answers the
    /// bridge's management requests and runs the host.
    fn strata_build(&self, version: &str, directory: u128, behaviour: Behaviour) -> Build {
        use sha2::{Digest, Sha256};
        let root = self.package_folder(ServingEngine::Strata, directory);
        let manifest = json!({
            "schema_version": 2,
            "id": "strata-inkling",
            "shape": "inkling2",
            "version": "1",
            "platform": "fake",
            "backend": "fake",
            "variant": "",
            "entrypoint": "strata-engine",
        })
        .to_string();
        let config = json!({
            "schema_version": 1,
            "release": version,
            "component_version": "1",
            "platform": "fake",
            "backend": "fake",
            "variant": "",
            "control_sha256": "",
            "engine_sha256": "",
            "engine_manifest_sha256": hex::encode(Sha256::digest(manifest.as_bytes())),
            "python": "bin/python",
            "engine": "engine/strata-engine",
            "weight_manifest": "",
            "weight_manifest_sha256": "",
        })
        .to_string();
        let files: [(&str, &[u8]); 5] = [
            ("run-config.json", config.as_bytes()),
            ("control/VERSION", b"1"),
            ("control/strata.py", b""),
            ("control/strata_control/management.py", b""),
            ("engine/engine-component.json", manifest.as_bytes()),
        ];
        for (file, bytes) in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        let engine = root.join("engine/strata-engine");
        runnable(&engine);
        let python = root.join("bin/python");
        runnable(&python);
        let launches = Arc::new(AtomicUsize::new(0));
        let counted = launches.clone();
        let release = self.release.clone();
        self.machine.register_program(
            &python,
            Arc::new(move |ctx: fake::ProcCtx, args: Vec<String>| {
                if args.iter().any(|arg| arg == "strata_control.management") {
                    strata_management(&ctx, &engine);
                    return;
                }
                counted.fetch_add(1, Ordering::AcqRel);
                match behaviour {
                    Behaviour::Ready => strata_host(&ctx),
                    Behaviour::Silent => serve(&ctx, None, ""),
                    Behaviour::Held => {
                        if held(&ctx, &release) {
                            strata_host(&ctx);
                        }
                    }
                    Behaviour::Fails => {}
                }
            }),
        );
        Build {
            package: json!({
                "version": version,
                "sha256": Sha256::digest(config.as_bytes()).to_vec(),
                "download_bytes": 1,
                "executable": "bin/python",
                "directory": uuid::Uuid::from_u128(directory),
            }),
            launches,
        }
    }

    fn write_builds(
        &self,
        engine: ServingEngine,
        active: Option<&Build>,
        previous: Option<&Build>,
        staged: Option<&Build>,
    ) {
        let inventory = json!({
            "active": active.map(|build| &build.package),
            "previous": previous.map(|build| &build.package),
            "staged": staged.map(|build| &build.package),
        });
        fs::write(
            slot_directory(&self.platform, slot_name(engine)).join("inventory.json"),
            inventory.to_string(),
        )
        .unwrap();
    }

    /// The bytes of the slot's inventory.
    fn inventory(&self, engine: ServingEngine) -> Vec<u8> {
        fs::read(slot_directory(&self.platform, slot_name(engine)).join("inventory.json")).unwrap()
    }

    /// The versions of the active and the previous build.
    fn versions(&self, engine: ServingEngine) -> (Option<String>, Option<String>) {
        let inventory = self.engines.store.inventory(slot_name(engine)).unwrap();
        (
            inventory.active.map(|package| package.version),
            inventory.previous.map(|package| package.version),
        )
    }

    /// Sends `command` on the CPU row and returns the slot once it has ended.
    fn command(&self, engine: ServingEngine, command: EngineCommand) -> Slot {
        self.send(&linux(ALL_PRESENT), engine, EngineBackend::Rocm, command)
            .unwrap();
        self.settled(engine)
    }

    /// An install of a build of `version` into the engine's slot through the package store, from
    /// a loopback download; with `whole` false the download stalls halfway.
    fn store_install(&self, engine: ServingEngine, version: &str, whole: bool) -> InstallJob {
        use sha2::{Digest, Sha256};
        let archive = build_archive();
        let pin = PackagePin {
            runtime: slot_name(engine).into(),
            version: version.into(),
            os: host_os(),
            arch: std::env::consts::ARCH.into(),
            url: archive_download(archive.clone(), whole),
            sha256: Sha256::digest(&archive).into(),
            download_bytes: archive.len() as u64,
            unpacked_limit: 64 * 1024,
            executable: "bin/engine".into(),
        };
        let runtime = self.runtime.as_ref().unwrap().handle();
        self.engines.store.install(runtime, pin).unwrap()
    }

    /// The package folder of the staged build, as its inventory names it.
    fn staged_directory(&self, engine: ServingEngine) -> u128 {
        let inventory: serde_json::Value = serde_json::from_slice(&self.inventory(engine)).unwrap();
        let directory = inventory["staged"]["directory"].as_str().unwrap();
        uuid::Uuid::parse_str(directory).unwrap().as_u128()
    }
}

fn start_on_cpu(model: &str) -> EngineCommand {
    start(model, Some(Vec::new()))
}

#[test]
fn a_staged_build_that_fails_leaves_the_inventory_as_it_was_and_the_row_names_the_model_that_runs()
{
    for engine in ENGINES {
        // The first build of the slot: nothing runs afterwards.
        let fixture = Fixture::serving(engine);
        let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Fails);
        fixture.write_builds(engine, None, None, Some(&staged));
        let inventory = fixture.inventory(engine);
        let slot = fixture.command(engine, start_on_cpu(model(engine)));
        assert_eq!(slot.failure, Some(Failure::Readiness.into()));
        assert_ne!(slot.process, EngineProcess::Running);
        assert_eq!(slot.model, None);
        assert_eq!(slot.install, EngineInstall::Staged);
        assert_eq!(staged.launches(), 1);
        assert_eq!(fixture.inventory(engine), inventory);

        // Beside an active build, which serves the model again.
        let fixture = Fixture::serving(engine);
        let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
        let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Fails);
        fixture.write_builds(engine, Some(&active), None, Some(&staged));
        let inventory = fixture.inventory(engine);
        let slot = fixture.command(engine, start_on_cpu(model(engine)));
        assert_eq!(slot.failure, Some(Failure::Readiness.into()));
        assert_eq!(slot.process, EngineProcess::Running);
        assert_eq!(slot.model.as_deref(), Some(model(engine)));
        assert_eq!(slot.version.as_deref(), Some("1.0.0"));
        assert_eq!((staged.launches(), active.launches()), (1, 1));
        assert_eq!(fixture.inventory(engine), inventory);
    }
}

#[test]
fn a_staged_build_that_is_stopped_while_it_starts_leaves_the_inventory_as_it_was() {
    for engine in ENGINES {
        let fixture = Fixture::serving(engine);
        let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
        let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Silent);
        fixture.write_builds(engine, Some(&active), None, Some(&staged));
        let inventory = fixture.inventory(engine);
        fixture
            .send(
                &linux(ALL_PRESENT),
                engine,
                EngineBackend::Rocm,
                start_on_cpu(model(engine)),
            )
            .unwrap();
        wait_until(|| staged.launches() == 1);
        let slot = fixture.command(engine, EngineCommand::Stop);
        assert_eq!(slot.failure, None);
        assert_eq!(slot.process, EngineProcess::Stopped);
        assert_eq!(slot.model, None);
        assert_eq!(slot.version.as_deref(), Some("1.0.0"));
        assert_eq!(active.launches(), 0);
        assert_eq!(fixture.inventory(engine), inventory);
    }
}

#[test]
fn rollback_reaches_each_adapter_and_makes_the_previous_build_active_once_it_is_ready() {
    for engine in ENGINES {
        let fixture = Fixture::serving(engine);
        let active = fixture.build(engine, "2.0.0", 1, Behaviour::Ready);
        // The previous build answers only once released, so the inventory is read while it loads.
        let previous = fixture.build(engine, "1.0.0", 2, Behaviour::Held);
        fixture.write_builds(engine, Some(&active), Some(&previous), None);
        let slot = fixture.command(engine, start_on_cpu(model(engine)));
        assert_eq!(slot.process, EngineProcess::Running);
        assert_eq!(slot.version.as_deref(), Some("2.0.0"));
        let inventory = fixture.inventory(engine);

        fixture
            .send(
                &linux(ALL_PRESENT),
                engine,
                EngineBackend::Rocm,
                EngineCommand::Rollback,
            )
            .unwrap();
        wait_until(|| previous.launches() == 1);
        assert_eq!(
            fixture.slot(engine).transition,
            Some(EngineTransition::RollingBack)
        );
        assert_eq!(fixture.inventory(engine), inventory);
        assert_eq!(
            fixture.versions(engine),
            (Some("2.0.0".into()), Some("1.0.0".into()))
        );

        fixture.release.store(true, Ordering::Release);
        let slot = fixture.settled(engine);
        assert_eq!(slot.failure, None);
        assert_eq!(slot.process, EngineProcess::Running);
        assert_eq!(slot.model.as_deref(), Some(model(engine)));
        assert_eq!(slot.version.as_deref(), Some("1.0.0"));
        assert_eq!((active.launches(), previous.launches()), (1, 1));
        assert_eq!(
            fixture.versions(engine),
            (Some("1.0.0".into()), Some("2.0.0".into()))
        );
    }
}

#[test]
fn a_rollback_without_a_previous_build_is_refused_before_the_stop_and_the_row_keeps_the_model_that_runs()
 {
    for engine in ENGINES {
        let fixture = Fixture::serving(engine);
        let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
        fixture.write_builds(engine, Some(&active), None, None);
        fixture.command(engine, start_on_cpu(model(engine)));
        let inventory = fixture.inventory(engine);

        let slot = fixture.command(engine, EngineCommand::Rollback);
        assert_eq!(slot.failure, Some(Failure::PackageMissing.into()));
        assert_eq!(slot.process, EngineProcess::Running);
        assert_eq!(slot.model.as_deref(), Some(model(engine)));
        // The server that ran was never stopped.
        assert_eq!(active.launches(), 1);
        assert_eq!(fixture.inventory(engine), inventory);
    }
}

#[test]
fn a_start_while_a_server_runs_leaves_the_same_model_and_replaces_another_model_or_build() {
    for engine in ENGINES {
        let fixture = Fixture::serving(engine);
        let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
        fixture.write_builds(engine, Some(&active), None, None);
        fixture.command(engine, start_on_cpu(model(engine)));

        // The same model and placement with no staged build: nothing changes.
        let slot = fixture.command(engine, start_on_cpu(model(engine)));
        assert_eq!(slot.failure, None);
        assert_eq!(slot.process, EngineProcess::Running);
        assert_eq!(slot.model.as_deref(), Some(model(engine)));
        assert_eq!(active.launches(), 1);

        match engine {
            // Strata serves one catalogue name: a staged build replaces the running one.
            ServingEngine::Strata => {
                let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
                fixture.write_builds(engine, Some(&active), None, Some(&staged));
                let slot = fixture.command(engine, start_on_cpu(STRATA_MODEL));
                assert_eq!(slot.failure, None);
                assert_eq!(slot.process, EngineProcess::Running);
                assert_eq!(slot.model.as_deref(), Some(STRATA_MODEL));
                assert_eq!((active.launches(), staged.launches()), (1, 1));
                assert_eq!(
                    fixture.versions(engine),
                    (Some("2.0.0".into()), Some("1.0.0".into()))
                );
            }
            // Another model goes through `apply`.
            ServingEngine::Vllm => {
                fixture.model_folder(engine, OTHER_VLLM_MODEL);
                let slot = fixture.command(engine, start_on_cpu(OTHER_VLLM_MODEL));
                assert_eq!(slot.failure, None);
                assert_eq!(slot.process, EngineProcess::Running);
                assert_eq!(slot.model.as_deref(), Some(OTHER_VLLM_MODEL));
                assert_eq!(active.launches(), 2);
            }
        }
    }
}

#[test]
fn a_fresh_engines_reads_the_saved_placement_from_the_profile_without_a_snapshot_before_it() {
    let fixture = Fixture::new();
    fixture.engines.test_gpu_profile(TestRow {
        engine: ServingEngine::Vllm,
        backend: EngineBackend::Rocm,
        cpu_fallback: false,
    });
    fixture.model_folder(ServingEngine::Vllm, VLLM_MODEL);
    let profile = json!({
        "schema_version": 1,
        "model": VLLM_MODEL,
        "model_directory": fixture.root.path(),
        "placement": {"devices": [ABSENT_CARD], "tensor_parallel": 1},
    });
    fs::write(
        slot_directory(&fixture.platform, vllm_serving::RUNTIME).join(vllm_serving::PROFILE),
        profile.to_string(),
    )
    .unwrap();
    // The command comes first, as from the CLI after a core restart.
    let (code, _, details) = refused(fixture.send(
        &linux(ALL_PRESENT),
        ServingEngine::Vllm,
        EngineBackend::Rocm,
        start(VLLM_MODEL, None),
    ));
    assert_eq!(code, ErrorCode::InvalidArgument);
    assert_eq!(
        details,
        json!({
            "pointer": "/command",
            "what": "placement",
            "engine": "vllm",
            "backend": "rocm",
            "refusal": "unknown_device",
        })
    );
    untouched(&fixture.slot(ServingEngine::Vllm));
}

#[test]
fn the_model_folder_stays_as_it_is_through_install_a_new_build_and_rollback() {
    for engine in ENGINES {
        let fixture = Fixture::serving(engine);
        let folder = slot_directory(&fixture.platform, slot_name(engine))
            .join(MODELS)
            .join(model(engine));
        let listing = || {
            let mut names: Vec<_> = fs::read_dir(&folder)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            (names, fs::read(folder.join(RUN_CONFIG)).unwrap())
        };
        let before = listing();
        let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
        fixture.write_builds(engine, Some(&active), None, None);
        let staged = if engine == ServingEngine::Vllm {
            // The store installs the new build into the slot, as the row's install does; core
            // pins no vLLM download, and Strata's pinned archives are out of a unit test's reach.
            let install = fixture.store_install(engine, "2.0.0", true);
            wait_until(|| !install.running());
            let progress = install.progress();
            assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
            assert_eq!(fixture.versions(engine), (Some("1.0.0".into()), None));
            assert_eq!(listing(), before);
            let staged =
                fixture.vllm_build("2.0.0", fixture.staged_directory(engine), Behaviour::Ready);
            // The row's own command leaves the folder alone too.
            fixture.command(engine, EngineCommand::Install);
            assert_eq!(listing(), before);
            staged
        } else {
            let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
            fixture.write_builds(engine, Some(&active), None, Some(&staged));
            staged
        };
        let slot = fixture.command(engine, start_on_cpu(model(engine)));
        assert_eq!(slot.version.as_deref(), Some("2.0.0"));
        assert_eq!((active.launches(), staged.launches()), (0, 1));
        assert_eq!(listing(), before);
        let slot = fixture.command(engine, EngineCommand::Rollback);
        assert_eq!(slot.version.as_deref(), Some("1.0.0"));
        assert_eq!(active.launches(), 1);
        assert_eq!(listing(), before);
    }
}

// The memory refusals and the served context on the row (local-engines.md 11.3, 11.5).

/// A Radeon that the fake platform reads, with a screen.
const CARD: &str = "pci:0000:03:00.0";
const GIB: u64 = 1024 * 1024 * 1024;
/// What the tiny model of `card_model_folder` needs free on a card with a screen: its weights,
/// its cache, the working memory and the 4 GiB kept free there (5.1, 11.4).
const TINY_REQUIRED: u64 = 1024 + 4 * 4096 + 8 * GIB;

fn radeon(memory: Option<GpuMemory>) -> CardMemory {
    CardMemory {
        id: CARD.into(),
        driver: CardDriver::Amdgpu,
        memory,
        may_have_screen: true,
    }
}

impl Fixture {
    /// A vLLM ROCm row of the test GPU profile on the fake card `card`, an active build
    /// that answers and the folder of a tiny model whose need the adapter can read.
    fn card_launch(&self, card: CardMemory) -> Build {
        self.engines.test_gpu_profile(TestRow {
            engine: ServingEngine::Vllm,
            backend: EngineBackend::Rocm,
            cpu_fallback: false,
        });
        self.engines.test_cards(vec![card]);
        self.model_folder(ServingEngine::Vllm, VLLM_MODEL);
        let folder = slot_directory(&self.platform, vllm_serving::RUNTIME)
            .join(MODELS)
            .join(VLLM_MODEL);
        let config = json!({ "num_hidden_layers": 1, "num_attention_heads": 1, "hidden_size": 1 });
        fs::write(folder.join("config.json"), config.to_string()).unwrap();
        fs::write(folder.join("model.safetensors"), [0; 1024]).unwrap();
        let active = self.build(ServingEngine::Vllm, "1.0.0", 1, Behaviour::Ready);
        self.write_builds(ServingEngine::Vllm, Some(&active), None, None);
        active
    }
}

impl Fixture {
    /// Use the Linux routes directly, without a test profile.
    fn pending_gpu(&self, engine: ServingEngine) {
        self.model_folder(engine, model(engine));
        if engine == ServingEngine::Vllm {
            let folder = slot_directory(&self.platform, vllm_serving::RUNTIME)
                .join(MODELS)
                .join(VLLM_MODEL);
            let config =
                json!({ "num_hidden_layers": 1, "num_attention_heads": 1, "hidden_size": 1 });
            fs::write(folder.join("config.json"), config.to_string()).unwrap();
            fs::write(folder.join("model.safetensors"), [0; 1024]).unwrap();
        }
        self.engines.test_cards(vec![radeon(Some(GpuMemory {
            total_bytes: 24 * GIB,
            available_bytes: 22 * GIB,
        }))]);
    }

    fn gpu_command(&self, engine: ServingEngine, command: EngineCommand) -> Slot {
        let backend = match engine {
            ServingEngine::Vllm => EngineBackend::Rocm,
            ServingEngine::Strata => EngineBackend::Hip,
        };
        self.send(&linux(ALL_PRESENT), engine, backend, command)
            .unwrap();
        self.settled(engine)
    }
}

#[test]
fn strata_refuses_a_chosen_card_before_touching_the_running_model() {
    let fixture = Fixture::new();
    let engine = ServingEngine::Strata;
    fixture.pending_gpu(engine);
    let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
    fixture.write_builds(engine, Some(&active), None, None);
    let running = fixture.gpu_command(engine, start(STRATA_MODEL, None));
    assert_eq!(running.process, EngineProcess::Running);
    let inventory = fixture.inventory(engine);
    let (code, _, details) = refused(fixture.send(
        &linux(ALL_PRESENT),
        engine,
        EngineBackend::Hip,
        EngineCommand::Start {
            model: STRATA_MODEL.into(),
            placement: Some(Placement {
                devices: vec![CARD.into()],
                tensor_parallel: None,
            }),
            retry_failed: false,
        },
    ));
    assert_eq!(code, ErrorCode::InvalidArgument);
    assert_eq!(
        details,
        json!({
            "pointer": "/command/placement",
            "what": "placement",
            "engine": "strata",
            "backend": "hip",
            "refusal": "backend_unsupported",
        })
    );
    let slot = fixture.slot(engine);
    assert_eq!(slot.process, EngineProcess::Running);
    assert_eq!(slot.model, running.model);
    assert_eq!(slot.transition, None);
    assert_eq!(slot.failure, None);
    assert_eq!(active.launches(), 1);
    assert_eq!(fixture.inventory(engine), inventory);
}

#[test]
fn pending_vllm_chooses_the_largest_compatible_card_and_honours_explicit_and_saved_placements() {
    let fixture = Fixture::new();
    let engine = ServingEngine::Vllm;
    fixture.pending_gpu(engine);
    let active = fixture.build(engine, "2.0.0", 1, Behaviour::Ready);
    let previous = fixture.build(engine, "1.0.0", 2, Behaviour::Ready);
    fixture.write_builds(engine, Some(&active), Some(&previous), None);
    let smaller = CardMemory {
        id: "pci:0000:04:00.0".into(),
        ..radeon(Some(GpuMemory {
            total_bytes: 16 * GIB,
            available_bytes: 14 * GIB,
        }))
    };
    let larger = radeon(Some(GpuMemory {
        total_bytes: 24 * GIB,
        available_bytes: 22 * GIB,
    }));
    let incompatible = CardMemory {
        id: "pci:0000:05:00.0".into(),
        driver: CardDriver::Nvidia,
        ..radeon(Some(GpuMemory {
            total_bytes: 48 * GIB,
            available_bytes: 46 * GIB,
        }))
    };
    fixture
        .engines
        .test_cards(vec![smaller.clone(), incompatible, larger]);
    let run = |command, expected: &str| {
        let row = vllm_row(fixture.gpu_command(engine, command));
        assert_eq!(row.gpu, EngineGpu::VerificationPending);
        assert_eq!(row.refusal, None);
        assert_eq!(row.process, EngineProcess::Running);
        assert_eq!(row.failure, None);
        let requested = row.placement.unwrap().requested.unwrap();
        assert_eq!(requested.devices, [expected]);
        assert_eq!(requested.tensor_parallel, Some(1));
    };
    run(start(VLLM_MODEL, None), CARD);
    run(start(VLLM_MODEL, Some(vec![&smaller.id])), &smaller.id);
    fixture.gpu_command(engine, EngineCommand::Stop);
    run(start(VLLM_MODEL, None), &smaller.id);
    run(EngineCommand::Rollback, &smaller.id);
    assert_eq!(fixture.versions(engine).0.as_deref(), Some("1.0.0"));
    assert_eq!(previous.launches(), 1);
}

#[test]
fn a_pending_gpu_launch_checks_the_memory_of_the_chosen_card_before_spawning() {
    let fixture = Fixture::new();
    let engine = ServingEngine::Vllm;
    fixture.pending_gpu(engine);
    fixture.engines.test_cards(vec![radeon(Some(GpuMemory {
        total_bytes: 24 * GIB,
        available_bytes: GIB,
    }))]);
    let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
    fixture.write_builds(engine, Some(&active), None, None);
    let row = vllm_row(fixture.gpu_command(engine, start(VLLM_MODEL, None)));
    assert_eq!(active.launches(), 0);
    assert_eq!(
        row.failure,
        Some(EngineFailure::GpuMemory(
            GpuMemoryRefusal::GpuMemoryShortage {
                device: CARD.into(),
                required: TINY_REQUIRED,
                required_is_estimate: true,
                available: GIB,
                total: 24 * GIB,
            }
        ))
    );
}

#[test]
fn freeing_card_memory_allows_the_staged_build_to_start_on_the_next_run() {
    let fixture = Fixture::new();
    let engine = ServingEngine::Vllm;
    fixture.pending_gpu(engine);
    let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
    let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
    fixture.write_builds(engine, Some(&active), None, Some(&staged));
    let inventory = fixture.inventory(engine);
    let run = || fixture.gpu_command(engine, start(VLLM_MODEL, None));
    fixture.engines.test_cards(vec![radeon(Some(GpuMemory {
        total_bytes: 24 * GIB,
        available_bytes: GIB,
    }))]);
    let refused = run();
    assert!(matches!(
        refused.failure,
        Some(EngineFailure::GpuMemory(
            GpuMemoryRefusal::GpuMemoryShortage { .. }
        ))
    ));
    assert_eq!(refused.install, EngineInstall::Installed);
    assert_eq!(refused.version.as_deref(), Some("1.0.0"));
    assert_eq!((active.launches(), staged.launches()), (0, 0));
    assert_eq!(fixture.inventory(engine), inventory);

    fixture.engines.test_cards(vec![radeon(Some(GpuMemory {
        total_bytes: 24 * GIB,
        available_bytes: 22 * GIB,
    }))]);
    let ready = run();
    assert_eq!(ready.failure, None);
    assert_eq!(ready.process, EngineProcess::Running);
    assert_eq!(ready.version.as_deref(), Some("2.0.0"));
    assert_eq!((active.launches(), staged.launches()), (0, 1));
}

#[test]
fn after_a_failed_gpu_update_run_uses_the_active_build_and_a_new_update_can_start() {
    for engine in ENGINES {
        let fixture = Fixture::new();
        fixture.pending_gpu(engine);
        let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
        let broken = fixture.build(engine, "2.0.0", 2, Behaviour::Fails);
        fixture.write_builds(engine, Some(&active), None, Some(&broken));
        let inventory = fixture.inventory(engine);
        let run = || fixture.gpu_command(engine, start(model(engine), None));
        let failed = run();
        assert_eq!(failed.failure, Some(Failure::Readiness.into()));
        assert_eq!(failed.install, EngineInstall::Staged);
        assert_eq!(failed.version.as_deref(), Some("1.0.0"));
        assert_eq!(failed.process, EngineProcess::Running);
        assert_eq!(fixture.inventory(engine), inventory);
        fixture.gpu_command(engine, EngineCommand::Stop);
        let retry = run();
        assert_eq!(retry.failure, None);
        assert_eq!(retry.version.as_deref(), Some("1.0.0"));
        assert_eq!(retry.process, EngineProcess::Running);
        assert_eq!((broken.launches(), active.launches()), (1, 2));
        fixture.gpu_command(engine, EngineCommand::Stop);
        let replacement = fixture.build(engine, "3.0.0", 3, Behaviour::Ready);
        fixture.write_builds(engine, Some(&active), None, Some(&replacement));
        assert_eq!(run().version.as_deref(), Some("3.0.0"));
        assert_eq!(replacement.launches(), 1);
    }
}

#[test]
fn a_failed_first_gpu_install_can_be_tried_again_without_an_active_build() {
    for engine in ENGINES {
        let fixture = Fixture::new();
        fixture.pending_gpu(engine);
        let staged = fixture.build(engine, "1.0.0", 1, Behaviour::Fails);
        fixture.write_builds(engine, None, None, Some(&staged));
        for attempt in 1..=2 {
            let slot = fixture.gpu_command(engine, start(model(engine), None));
            assert_eq!(slot.failure, Some(Failure::Readiness.into()));
            assert_eq!(slot.install, EngineInstall::Staged);
            assert_eq!(slot.version, None);
            assert_ne!(slot.process, EngineProcess::Running);
            assert_eq!(staged.launches(), attempt);
        }
    }
}

/// The vLLM row of a Linux snapshot with `slot` as its slot.
fn vllm_row(slot: Slot) -> Engine {
    let readings = Readings {
        vllm: slot,
        ..readings(PINNED, ALL_PRESENT)
    };
    find(
        &rows(EnginePlatform::LinuxX86_64, &readings),
        EngineId::Vllm,
        Some(EngineBackend::Rocm),
    )
    .clone()
}

#[test]
fn both_memory_refusals_of_a_card_launch_reach_the_row_with_the_card_and_its_numbers() {
    let shortage = radeon(Some(GpuMemory {
        total_bytes: 24 * GIB,
        available_bytes: TINY_REQUIRED - 1,
    }));
    let cases = [
        (
            shortage,
            json!({
                "code": "gpu_memory_shortage",
                "device": CARD,
                "required": TINY_REQUIRED,
                "required_is_estimate": true,
                "available": TINY_REQUIRED - 1,
                "total": 24 * GIB,
            }),
        ),
        (
            radeon(None),
            json!({ "code": "gpu_memory_unknown", "device": CARD }),
        ),
    ];
    for (card, failure) in cases {
        let fixture = Fixture::new();
        let active = fixture.card_launch(card);
        let slot = fixture.command(ServingEngine::Vllm, start(VLLM_MODEL, Some(vec![CARD])));
        assert_eq!(serde_json::to_value(&slot.failure).unwrap(), failure);
        assert_eq!(slot.process, EngineProcess::Stopped);
        assert_eq!(slot.model, None);
        assert_eq!(slot.served_context, None);
        // Refused before the build is launched.
        assert_eq!(active.launches(), 0);
        let row = serde_json::to_value(vllm_row(slot)).unwrap();
        assert_eq!(row["failure"], failure);
    }
}

#[test]
fn a_running_vllm_row_carries_the_context_its_server_reports_and_drops_it_once_stopped() {
    let fixture = Fixture::serving(ServingEngine::Vllm);
    let active = fixture.build(ServingEngine::Vllm, "1.0.0", 1, Behaviour::Ready);
    fixture.write_builds(ServingEngine::Vllm, Some(&active), None, None);
    let slot = fixture.command(ServingEngine::Vllm, start_on_cpu(VLLM_MODEL));
    assert_eq!(slot.process, EngineProcess::Running);
    // The fake server reports a `max_model_len` of 4096 for the name it serves.
    assert_eq!(slot.served_context, Some(4096));
    assert_eq!(vllm_row(slot).served_context, Some(4096));

    let slot = fixture.command(ServingEngine::Vllm, EngineCommand::Stop);
    assert_eq!(slot.process, EngineProcess::Stopped);
    assert_eq!(slot.served_context, None);
    assert_eq!(vllm_row(slot).served_context, None);
}

#[test]
fn a_row_whose_server_is_replaced_carries_no_served_context_while_the_new_one_starts() {
    let fixture = Fixture::serving(ServingEngine::Vllm);
    let active = fixture.build(ServingEngine::Vllm, "1.0.0", 1, Behaviour::Ready);
    fixture.write_builds(ServingEngine::Vllm, Some(&active), None, None);
    let slot = fixture.command(ServingEngine::Vllm, start_on_cpu(VLLM_MODEL));
    assert_eq!(slot.served_context, Some(4096));

    // A staged build replaces the running server and never answers.
    let staged = fixture.build(ServingEngine::Vllm, "2.0.0", 2, Behaviour::Silent);
    fixture.write_builds(ServingEngine::Vllm, Some(&active), None, Some(&staged));
    fixture
        .send(
            &linux(ALL_PRESENT),
            ServingEngine::Vllm,
            EngineBackend::Rocm,
            start_on_cpu(VLLM_MODEL),
        )
        .unwrap();
    wait_until(|| staged.launches() == 1);
    let slot = fixture.slot(ServingEngine::Vllm);
    assert_eq!(slot.transition, Some(EngineTransition::Starting));
    assert_eq!(slot.served_context, None);
    assert_eq!(vllm_row(slot).served_context, None);
    fixture
        .send(
            &linux(ALL_PRESENT),
            ServingEngine::Vllm,
            EngineBackend::Rocm,
            EngineCommand::Stop,
        )
        .unwrap();
    fixture.settled(ServingEngine::Vllm);
}

#[test]
fn a_context_outside_the_range_of_the_schema_leaves_the_running_row_without_one() {
    for reported in [0, 16_777_217] {
        let fixture = Fixture::serving(ServingEngine::Vllm);
        let active = fixture.vllm_build_reporting("1.0.0", 1, Behaviour::Ready, reported);
        fixture.write_builds(ServingEngine::Vllm, Some(&active), None, None);
        let slot = fixture.command(ServingEngine::Vllm, start_on_cpu(VLLM_MODEL));
        assert_eq!(slot.process, EngineProcess::Running, "{reported}");
        assert_eq!(slot.served_context, None, "{reported}");
        let row = serde_json::to_value(vllm_row(slot)).unwrap();
        assert!(row.get("served_context").is_none(), "{row}");
        fixture.command(ServingEngine::Vllm, EngineCommand::Stop);
    }
}

/// Fail the first spawn of the staged server, after Strata's management request has
/// succeeded. The fake platform otherwise starts every registered program.
struct FailStagedSpawn {
    processes: Arc<dyn ade_platform::ProcessSupervisor>,
    package: PathBuf,
    failed: AtomicBool,
}

impl ade_platform::ProcessSupervisor for FailStagedSpawn {
    fn spawn_piped(
        &self,
        spec: &ade_platform::LaunchSpec,
        stdio: ade_platform::PipedStdio,
    ) -> Result<ade_platform::PipedChild, ade_platform::PlatformError> {
        if !stdio.stdin
            && spec.program.starts_with(&self.package)
            && !self.failed.swap(true, Ordering::AcqRel)
        {
            return Err(ade_platform::PlatformError::NotFound {
                what: "program",
                detail: "the staged server could not start".into(),
            });
        }
        self.processes.spawn_piped(spec, stdio)
    }

    fn find_survivors(
        &self,
        recorded: &[ade_platform::RecordedTree],
    ) -> Result<Vec<ade_platform::Survivors>, ade_platform::PlatformError> {
        self.processes.find_survivors(recorded)
    }

    fn kill_survivor(
        &self,
        survivor: &ade_platform::ExactSurvivor,
    ) -> Result<ade_platform::KillOutcome, ade_platform::PlatformError> {
        self.processes.kill_survivor(survivor)
    }

    fn current(&self) -> Result<ade_platform::ProcessIdentity, ade_platform::PlatformError> {
        self.processes.current()
    }

    fn boot_id(&self) -> ade_platform::BootId {
        self.processes.boot_id()
    }

    fn current_user(&self) -> ade_platform::UserId {
        self.processes.current_user()
    }
}

impl Fixture {
    fn fail_staged_spawn(&mut self, engine: ServingEngine) {
        self.platform.processes = Arc::new(FailStagedSpawn {
            processes: self.platform.processes.clone(),
            package: self.package_folder(engine, 2),
            failed: AtomicBool::new(false),
        });
        self.engines = Arc::new(Engines::new(&self.platform));
    }

    /// Answer the staged tuple's first management request with a bad plan or a refusal.
    /// All later requests and the host use the normal fake program.
    fn fail_first_strata_plan(&self, reply: Value) {
        let root = self.package_folder(ServingEngine::Strata, 2);
        let engine = root.join("engine/strata-engine");
        let failed = AtomicBool::new(false);
        self.machine.register_program(
            root.join("bin/python"),
            Arc::new(move |ctx: fake::ProcCtx, args: Vec<String>| {
                if !args.iter().any(|arg| arg == "strata_control.management") {
                    strata_host(&ctx);
                } else if failed.swap(true, Ordering::AcqRel) {
                    strata_management(&ctx, &engine);
                } else {
                    let _ = ctx.write_out(reply.to_string().as_bytes());
                }
            }),
        );
    }

    fn check_failed_update(&self, engine: ServingEngine, active: &Build) {
        let inventory = self.inventory(engine);
        let run = || self.gpu_command(engine, start(model(engine), None));
        let failed = run();
        assert_eq!(failed.failure, Some(Failure::Process.into()));
        assert_eq!(failed.install, EngineInstall::Staged);
        assert_eq!(failed.version.as_deref(), Some("1.0.0"));
        assert_eq!(failed.process, EngineProcess::Running);
        assert_eq!(active.launches(), 1);
        assert_eq!(self.inventory(engine), inventory);
        self.gpu_command(engine, EngineCommand::Stop);
        let retry = run();
        assert_eq!(retry.failure, None);
        assert_eq!(retry.version.as_deref(), Some("1.0.0"));
        assert_eq!(retry.process, EngineProcess::Running);
        assert_eq!(active.launches(), 2);
        assert_eq!(self.inventory(engine), inventory);
    }

    fn check_first_install_retry(&self, engine: ServingEngine, failure: Failure) {
        let run = || self.gpu_command(engine, start(model(engine), None));
        let failed = run();
        assert_eq!(failed.failure, Some(failure.into()));
        assert_eq!(failed.install, EngineInstall::Staged);
        assert_eq!(failed.version, None);
        assert_ne!(failed.process, EngineProcess::Running);
        let ready = run();
        assert_eq!(ready.failure, None);
        assert_eq!(ready.install, EngineInstall::Installed);
        assert_eq!(ready.version.as_deref(), Some("2.0.0"));
        assert_eq!(ready.process, EngineProcess::Running);
        assert_eq!(self.versions(engine), (Some("2.0.0".into()), None));
    }
}

fn check_failed_server_spawn(engine: ServingEngine) {
    let mut fixture = Fixture::new();
    fixture.fail_staged_spawn(engine);
    fixture.pending_gpu(engine);
    let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
    let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
    fixture.write_builds(engine, Some(&active), None, Some(&staged));
    fixture.check_failed_update(engine, &active);
    assert_eq!(staged.launches(), 0);
}

#[test]
fn a_failed_strata_spawn_keeps_the_active_build_on_the_next_run() {
    check_failed_server_spawn(ServingEngine::Strata);
}

#[test]
fn a_failed_vllm_spawn_keeps_the_active_build_on_the_next_run() {
    check_failed_server_spawn(ServingEngine::Vllm);
}

#[test]
fn a_broken_strata_plan_or_a_mismatched_engine_keeps_the_active_build_on_the_next_run() {
    let engine = ServingEngine::Strata;
    for reply in [
        json!({"schema_version": 1, "ok": true}),
        json!({"schema_version": 1, "ok": true, "plan": {
            "launch": {"profile_revision": "0123456789abcdef", "engine_exe": "another-engine"},
            "source_sha256": "ab".repeat(32),
        }}),
    ] {
        let fixture = Fixture::new();
        fixture.pending_gpu(engine);
        let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
        let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
        fixture.write_builds(engine, Some(&active), None, Some(&staged));
        fixture.fail_first_strata_plan(reply);
        fixture.check_failed_update(engine, &active);
    }
}

#[test]
fn a_strata_profile_refusal_leaves_the_staged_build_eligible() {
    let engine = ServingEngine::Strata;
    let fixture = Fixture::new();
    fixture.pending_gpu(engine);
    let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
    let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
    fixture.write_builds(engine, Some(&active), None, Some(&staged));
    fixture.fail_first_strata_plan(
        json!({"schema_version": 1, "ok": false, "error": "invalid_profile"}),
    );
    let run = || fixture.gpu_command(engine, start(STRATA_MODEL, None));
    let refused = run();
    assert_eq!(refused.failure, Some(Failure::Process.into()));
    assert_eq!(refused.install, EngineInstall::Installed);
    assert_eq!(refused.version.as_deref(), Some("1.0.0"));
    assert_eq!(active.launches(), 1);
    let ready = run();
    assert_eq!(ready.failure, None);
    assert_eq!(ready.version.as_deref(), Some("2.0.0"));
}

#[test]
fn a_first_install_can_start_after_a_failed_spawn_or_plan() {
    for engine in ENGINES {
        let mut fixture = Fixture::new();
        fixture.fail_staged_spawn(engine);
        fixture.pending_gpu(engine);
        let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
        fixture.write_builds(engine, None, None, Some(&staged));
        fixture.check_first_install_retry(engine, Failure::Process);
        assert_eq!(staged.launches(), 1);
    }
    let engine = ServingEngine::Strata;
    let fixture = Fixture::new();
    fixture.pending_gpu(engine);
    let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
    fixture.write_builds(engine, None, None, Some(&staged));
    fixture.fail_first_strata_plan(json!({"schema_version": 1, "ok": true}));
    fixture.check_first_install_retry(engine, Failure::Process);
}

#[test]
fn freeing_memory_after_a_first_install_allows_the_same_build_to_start() {
    let engine = ServingEngine::Vllm;
    let fixture = Fixture::new();
    fixture.pending_gpu(engine);
    let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
    fixture.write_builds(engine, None, None, Some(&staged));
    let run = || fixture.gpu_command(engine, start(VLLM_MODEL, None));
    fixture.engines.test_cards(vec![radeon(Some(GpuMemory {
        total_bytes: 24 * GIB,
        available_bytes: GIB,
    }))]);
    let refused = run();
    assert!(matches!(
        refused.failure,
        Some(EngineFailure::GpuMemory(
            GpuMemoryRefusal::GpuMemoryShortage { .. }
        ))
    ));
    assert_eq!(refused.install, EngineInstall::Staged);
    assert_eq!(refused.version, None);
    assert_eq!(staged.launches(), 0);
    fixture.engines.test_cards(vec![radeon(Some(GpuMemory {
        total_bytes: 24 * GIB,
        available_bytes: 22 * GIB,
    }))]);
    let ready = run();
    assert_eq!(ready.failure, None);
    assert_eq!(ready.install, EngineInstall::Installed);
    assert_eq!(ready.version.as_deref(), Some("2.0.0"));
    assert_eq!(ready.process, EngineProcess::Running);
    assert_eq!(staged.launches(), 1);
}

#[test]
fn native_strata_starts_without_a_card_list() {
    for (platform, backend) in [
        (EnginePlatform::MacosArm64, EngineBackend::Metal),
        (EnginePlatform::WindowsX86_64, EngineBackend::Hip),
    ] {
        let fixture = Fixture::new();
        let engine = ServingEngine::Strata;
        fixture.engines.test_cards(Vec::new());
        fixture.model_folder(engine, STRATA_MODEL);
        let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
        fixture.write_builds(engine, Some(&active), None, None);
        let host = Host {
            platform: Some(platform),
            ..linux(ALL_PRESENT)
        };
        fixture
            .send(&host, engine, backend, start(STRATA_MODEL, None))
            .unwrap();
        let running = fixture.settled(engine);
        assert_eq!(running.failure, None);
        assert_eq!(running.process, EngineProcess::Running);
        assert_eq!(active.launches(), 1);
    }
}

#[test]
fn after_two_readiness_failures_the_same_first_build_can_become_active() {
    for engine in ENGINES {
        let fixture = Fixture::new();
        fixture.pending_gpu(engine);
        let staged = fixture.build(engine, "2.0.0", 2, Behaviour::Fails);
        fixture.write_builds(engine, None, None, Some(&staged));
        let run = || fixture.gpu_command(engine, start(model(engine), None));
        for attempt in 1..=2 {
            let failed = run();
            assert_eq!(failed.failure, Some(Failure::Readiness.into()));
            assert_eq!(failed.version, None);
            assert_eq!(staged.launches(), attempt);
        }
        // The same package can now finish starting. Its inventory entry and core stay put.
        let ready = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
        assert_eq!(ready.package, staged.package);
        let running = run();
        assert_eq!(running.failure, None);
        assert_eq!(running.process, EngineProcess::Running);
        assert_eq!(running.version.as_deref(), Some("2.0.0"));
        assert_eq!(ready.launches(), 1);
    }
}

/// A `start` that tries the marked build again (ADE-814).
fn retry(model: &str) -> EngineCommand {
    EngineCommand::Start {
        model: model.into(),
        placement: None,
        retry_failed: true,
    }
}

impl Fixture {
    /// An active build beside an update that failed to start, both engines stopped again.
    fn marked_update(engine: ServingEngine) -> (Self, Build, Build) {
        let fixture = Fixture::new();
        fixture.pending_gpu(engine);
        let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
        let update = fixture.build(engine, "2.0.0", 2, Behaviour::Fails);
        fixture.write_builds(engine, Some(&active), None, Some(&update));
        fixture.gpu_command(engine, start(model(engine), None));
        fixture.gpu_command(engine, EngineCommand::Stop);
        (fixture, active, update)
    }

    fn refused_retry(&self, engine: ServingEngine) {
        let backend = match engine {
            ServingEngine::Vllm => EngineBackend::Rocm,
            ServingEngine::Strata => EngineBackend::Hip,
        };
        let files = self.files();
        let before = self.slot(engine);
        let (code, _, details) =
            refused(self.send(&linux(ALL_PRESENT), engine, backend, retry(model(engine))));
        assert_eq!(code, ErrorCode::InvalidArgument);
        assert_eq!(details, json!({"pointer": "/command/retry_failed"}));
        let after = self.slot(engine);
        assert_eq!(after.transition, None);
        assert_eq!(after.process, before.process);
        assert_eq!(after.failure, before.failure);
        assert_eq!(self.files(), files);
    }
}

#[test]
fn a_marked_update_tried_again_starts_and_becomes_the_active_build() {
    for engine in ENGINES {
        let (fixture, active, update) = Fixture::marked_update(engine);
        let stopped = fixture.slot(engine);
        assert_eq!(stopped.failure, None);
        assert_eq!(stopped.install, EngineInstall::Installed);
        assert!(stopped.update_failed);
        // What stopped it is gone: the same package starts now.
        let ready = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
        assert_eq!(ready.package, update.package);
        let running = fixture.gpu_command(engine, retry(model(engine)));
        assert_eq!(running.failure, None);
        assert_eq!(running.process, EngineProcess::Running);
        assert_eq!(running.version.as_deref(), Some("2.0.0"));
        assert_eq!(running.install, EngineInstall::Installed);
        assert!(!running.update_failed);
        assert_eq!((ready.launches(), active.launches()), (1, 1));
        assert_eq!(
            fixture.versions(engine),
            (Some("2.0.0".into()), Some("1.0.0".into()))
        );
    }
}

#[test]
fn a_marked_update_that_fails_again_brings_the_active_build_back_and_stays_marked() {
    for engine in ENGINES {
        let (fixture, active, update) = Fixture::marked_update(engine);
        let inventory = fixture.inventory(engine);
        let failed = fixture.gpu_command(engine, retry(model(engine)));
        assert_eq!(failed.failure, Some(Failure::Readiness.into()));
        assert_eq!(failed.install, EngineInstall::Staged);
        assert_eq!(failed.version.as_deref(), Some("1.0.0"));
        assert_eq!(failed.process, EngineProcess::Running);
        assert!(failed.update_failed);
        assert_eq!((update.launches(), active.launches()), (2, 2));
        assert_eq!(fixture.inventory(engine), inventory);
        fixture.gpu_command(engine, EngineCommand::Stop);
        // Without the field the start still skips the marked build.
        let ordinary = fixture.gpu_command(engine, start(model(engine), None));
        assert_eq!(ordinary.failure, None);
        assert_eq!(ordinary.version.as_deref(), Some("1.0.0"));
        assert_eq!((update.launches(), active.launches()), (2, 3));
        assert!(ordinary.update_failed);
    }
}

#[test]
fn a_retry_refused_for_card_memory_or_stopped_keeps_the_mark() {
    let engine = ServingEngine::Vllm;
    let (fixture, _, update) = Fixture::marked_update(engine);
    fixture.engines.test_cards(vec![radeon(Some(GpuMemory {
        total_bytes: 24 * GIB,
        available_bytes: GIB,
    }))]);
    let refused = fixture.gpu_command(engine, retry(VLLM_MODEL));
    assert!(matches!(
        refused.failure,
        Some(EngineFailure::GpuMemory(
            GpuMemoryRefusal::GpuMemoryShortage { .. }
        ))
    ));
    assert!(refused.update_failed);
    assert_eq!(refused.install, EngineInstall::Staged);
    assert_eq!(update.launches(), 1);

    fixture.engines.test_cards(vec![radeon(Some(GpuMemory {
        total_bytes: 24 * GIB,
        available_bytes: 22 * GIB,
    }))]);
    let silent = fixture.build(engine, "2.0.0", 2, Behaviour::Silent);
    fixture
        .send(
            &linux(ALL_PRESENT),
            engine,
            EngineBackend::Rocm,
            retry(VLLM_MODEL),
        )
        .unwrap();
    wait_until(|| silent.launches() == 1);
    // While it starts, the row says so and nothing about the earlier failure.
    let starting = fixture.slot(engine);
    assert_eq!(starting.transition, Some(EngineTransition::Starting));
    assert!(!starting.update_failed);
    let stopped = fixture.gpu_command(engine, EngineCommand::Stop);
    assert_eq!(stopped.failure, None);
    assert_eq!(stopped.version.as_deref(), Some("1.0.0"));
    assert!(stopped.update_failed);

    // Refused before the launch while the previous version comes back: still a failed update.
    let engine = ServingEngine::Strata;
    let (fixture, active, _) = Fixture::marked_update(engine);
    fixture.fail_first_strata_plan(
        json!({"schema_version": 1, "ok": false, "error": "invalid_profile"}),
    );
    let refused = fixture.gpu_command(engine, retry(STRATA_MODEL));
    assert_eq!(refused.failure, Some(Failure::Process.into()));
    assert_eq!(refused.process, EngineProcess::Running);
    assert_eq!(refused.install, EngineInstall::Staged);
    assert_eq!(active.launches(), 2);
}

#[test]
fn a_retry_without_the_marked_build_staged_is_refused_and_starts_nothing() {
    for engine in ENGINES {
        // Nothing marked: an update that was never tried.
        let fixture = Fixture::new();
        fixture.pending_gpu(engine);
        let active = fixture.build(engine, "1.0.0", 1, Behaviour::Ready);
        let update = fixture.build(engine, "2.0.0", 2, Behaviour::Ready);
        fixture.write_builds(engine, Some(&active), None, Some(&update));
        fixture.refused_retry(engine);
        assert_eq!((update.launches(), active.launches()), (0, 0));

        // Another build staged since the mark.
        let (fixture, active, _) = Fixture::marked_update(engine);
        let replacement = fixture.build(engine, "3.0.0", 3, Behaviour::Ready);
        fixture.write_builds(engine, Some(&active), None, Some(&replacement));
        assert!(!fixture.slot(engine).update_failed);
        fixture.refused_retry(engine);
        assert_eq!((replacement.launches(), active.launches()), (0, 1));

        // No active build: a first installation is tried again by the ordinary start.
        let fixture = Fixture::new();
        fixture.pending_gpu(engine);
        let first = fixture.build(engine, "1.0.0", 1, Behaviour::Fails);
        fixture.write_builds(engine, None, None, Some(&first));
        let failed = fixture.gpu_command(engine, start(model(engine), None));
        assert!(!failed.update_failed);
        fixture.refused_retry(engine);
        assert_eq!(first.launches(), 1);
    }
}

#[test]
fn a_row_names_only_the_models_on_the_disk_that_a_start_would_take() {
    let fixture = Fixture::new();
    let registry = Registry::new(&fixture.platform);
    let engines = registry.engines.as_ref().unwrap();
    let named = |engine| match engine {
        ServingEngine::Strata => engines.strata().startable,
        ServingEngine::Vllm => engines.vllm().startable,
    };
    let folder = |engine| {
        slot_directory(&fixture.platform, slot_name(engine))
            .join(MODELS)
            .join(model(engine))
    };
    let refresh = || {
        registry
            .action(
                fixture.runtime.as_ref().unwrap().handle(),
                &fixture.platform.machine_load,
                &crate::wire::local_models::Action::Refresh,
            )
            .unwrap();
    };

    // No folder.
    for engine in ENGINES {
        assert_eq!(named(engine), Some(Vec::new()), "{engine:?}");
    }

    // A folder without all that a start reads: no run configuration for Strata, no weights
    // for vLLM.
    for engine in ENGINES {
        fs::create_dir_all(folder(engine)).unwrap();
    }
    let config = json!({ "num_hidden_layers": 1, "num_attention_heads": 1, "hidden_size": 1 });
    fs::write(
        folder(ServingEngine::Vllm).join("config.json"),
        config.to_string(),
    )
    .unwrap();
    refresh();
    for engine in ENGINES {
        assert_eq!(named(engine), Some(Vec::new()), "{engine:?}");
    }

    // A complete folder. A snapshot reads none of its files, so it has the last reading.
    fs::write(folder(ServingEngine::Strata).join(RUN_CONFIG), "{}").unwrap();
    fs::write(
        folder(ServingEngine::Vllm).join("model.safetensors"),
        [0; 1024],
    )
    .unwrap();
    for engine in ENGINES {
        assert_eq!(named(engine), Some(Vec::new()), "{engine:?}");
    }
    refresh();
    for engine in ENGINES {
        assert_eq!(
            named(engine),
            Some(vec![model(engine).to_owned()]),
            "{engine:?}"
        );
    }
    // The start of core reads them too.
    assert_eq!(
        Engines::new(&fixture.platform).vllm().startable,
        Some(vec![VLLM_MODEL.to_owned()])
    );

    // The row of a slot with a build carries the names, a row without one none.
    assert_eq!(vllm_row(engines.vllm()).startable_models, None);
    write_inventory(
        &fixture.platform,
        vllm_serving::RUNTIME,
        Some("0.34.0"),
        None,
    );
    assert_eq!(
        vllm_row(engines.vllm()).startable_models,
        Some(vec![VLLM_MODEL.to_owned()])
    );
}
