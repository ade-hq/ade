use std::{fs, path::Path};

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
