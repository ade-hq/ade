use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use ade_platform::fake::{self, FakeConfig};
use serde_json::json;

use super::*;
use crate::{
    local_models::Registry, runtime_packages::vllm::MIN_GLIBC, wire::local_models::Placement,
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
        assert_eq!(rows[1..], present[1..], "{host:?}");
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
        let (platform, machine) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let engines = Arc::new(Engines::new(&platform));
        Self {
            root,
            platform,
            machine,
            engines,
            runtime: Some(tokio::runtime::Runtime::new().unwrap()),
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
    }
}

fn cpu_row(engine: ServingEngine, backend: EngineBackend) -> TestRow {
    TestRow {
        engine,
        backend,
        cpu_fallback: true,
        verified: false,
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
fn an_unverified_row_refuses_install_start_and_rollback_before_anything_changes() {
    let fixture = Fixture::new();
    fixture.model_folder(ServingEngine::Strata, STRATA_MODEL);
    let files = fixture.files();
    for command in [
        EngineCommand::Install,
        start(STRATA_MODEL, Some(Vec::new())),
        start(STRATA_MODEL, Some(vec![ABSENT_CARD])),
        start(STRATA_MODEL, None),
        EngineCommand::Rollback,
    ] {
        let (code, message, details) = refused(fixture.send(
            &linux(ALL_PRESENT),
            ServingEngine::Strata,
            EngineBackend::Hip,
            command,
        ));
        assert_eq!(code, ErrorCode::Unsupported);
        assert_eq!(message, "This engine is not verified on a GPU yet");
        assert_eq!(
            details,
            json!({"what": "gpu_verification", "engine": "strata", "backend": "hip"})
        );
    }
    untouched(&fixture.slot(ServingEngine::Strata));
    assert_eq!(fixture.files(), files);
}

#[test]
fn a_placement_that_core_refuses_names_the_given_or_the_saved_one() {
    let fixture = Fixture::new();
    fixture.engines.test_gpu_profile(TestRow {
        engine: ServingEngine::Vllm,
        backend: EngineBackend::Rocm,
        cpu_fallback: false,
        verified: true,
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
    for engine in [ServingEngine::Strata, ServingEngine::Vllm] {
        fixture
            .engines
            .test_gpu_profile(cpu_row(engine, EngineBackend::Rocm));
    }
    let files = fixture.files();
    let model = |pointer: &str, engine: &str| json!({"pointer": pointer, "what": "model", "engine": engine, "backend": "rocm"});
    for (engine, command, details) in [
        // A name that the engine does not serve.
        (
            ServingEngine::Vllm,
            start(STRATA_MODEL, Some(Vec::new())),
            model("/command/model", "vllm"),
        ),
        // A reviewed name without its folder.
        (
            ServingEngine::Vllm,
            start(VLLM_MODEL, Some(Vec::new())),
            model("/command/model", "vllm"),
        ),
        (
            ServingEngine::Strata,
            start(STRATA_MODEL, Some(Vec::new())),
            model("/command/model", "strata"),
        ),
        // A rollback without a saved profile names no model.
        (
            ServingEngine::Vllm,
            EngineCommand::Rollback,
            model("/command", "vllm"),
        ),
    ] {
        let (code, _, found) =
            refused(fixture.send(&linux(ALL_PRESENT), engine, EngineBackend::Rocm, command));
        assert_eq!(code, ErrorCode::InvalidArgument);
        assert_eq!(found, details);
        untouched(&fixture.slot(engine));
    }
    assert_eq!(fixture.files(), files);
}

#[test]
fn stop_and_cancel_install_pass_the_refusing_steps_and_reach_the_adapter() {
    let fixture = Fixture::new();
    // A row that the host refuses (step 2) and a row without GPU evidence (step 3).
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
