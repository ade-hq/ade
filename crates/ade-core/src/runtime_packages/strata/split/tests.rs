use super::*;
use crate::runtime_packages::strata::{MACOS, WINDOWS};

const GIB: u64 = 1024 * 1024 * 1024;
const LAYERS: u32 = 48;
const SOURCE: &str = r#"{"exe":"engine","backend":"hip","gpu_roles":{"0":"main"},"model":"pack"}"#;

const LINUX_PACK: Pack<'static> = Pack {
    backend: LINUX.backend,
    engine_sha256: LINUX.engine.sha256,
};
const WINDOWS_PACK: Pack<'static> = Pack {
    backend: WINDOWS.backend,
    engine_sha256: WINDOWS.engine.sha256,
};
const MACOS_PACK: Pack<'static> = Pack {
    backend: MACOS.backend,
    engine_sha256: MACOS.engine.sha256,
};

fn card(id: &str, backends: &[EngineBackend], unified: bool) -> Device {
    Device {
        id: id.into(),
        backends: backends.to_vec(),
        name: "fixture card".into(),
        total_bytes: 24 * GIB,
        available_bytes: Some(23 * GIB),
        unified,
    }
}

/// An NVIDIA card first, then two Radeon cards and a processor's own Radeon graphics.
fn host() -> Vec<Device> {
    use EngineBackend::{Cuda13, Hip, Rocm, Vulkan};
    vec![
        card("pci:0000:01:00.0", &[Cuda13, Vulkan], false),
        card("pci:0000:03:00.0", &[Rocm, Hip, Vulkan], false),
        card("pci:0000:04:00.0", &[Rocm, Hip, Vulkan], false),
        card("pci:0000:05:00.0", &[Rocm, Hip, Vulkan], false),
        card("pci:0000:0c:00.0", &[Hip, Vulkan], true),
    ]
}

fn placement(devices: &[&str]) -> Placement {
    Placement {
        devices: devices.iter().map(|&id| id.into()).collect(),
        tensor_parallel: None,
    }
}

fn plan(pack: Pack<'_>, requested: &Placement) -> Result<SplitPlan, SplitRefusal> {
    plan_split(pack, requested, &host(), LAYERS, SOURCE.as_bytes())
}

fn written(plan: &SplitPlan) -> Value {
    serde_json::from_slice(&plan.write(SOURCE.as_bytes()).unwrap()).unwrap()
}

#[test]
fn two_cards_of_one_make_run_in_the_requested_order_with_the_automatic_split() {
    let plan = plan(
        LINUX_PACK,
        &placement(&["pci:0000:04:00.0", "pci:0000:03:00.0"]),
    )
    .unwrap();
    // The NVIDIA card lists no HIP backend, so the Radeon cards are numbered from 0.
    assert_eq!(plan.cards, [1, 0]);
    assert_eq!(plan.source_sha256, hex::encode(Sha256::digest(SOURCE)));
    assert_eq!(
        written(&plan),
        json!({
            "exe": "engine",
            "backend": "hip",
            "model": "pack",
            "gpu": [1, 0],
            "gpu_order": "as_given",
            "layer_split": "auto",
        })
    );
}

#[test]
fn three_cards_on_the_linux_pack_are_one_split() {
    let plan = plan(
        LINUX_PACK,
        &placement(&["pci:0000:03:00.0", "pci:0000:05:00.0", "pci:0000:04:00.0"]),
    )
    .unwrap();
    assert_eq!(plan.cards, [0, 2, 1]);
    assert_eq!(written(&plan)["gpu"], json!([0, 2, 1]));
}

#[test]
fn built_in_graphics_listed_first_moves_every_card_number_up_by_one() {
    use EngineBackend::{Hip, Rocm, Vulkan};
    // Strata v0.2.33 numbers every GPU node of the KFD topology, built-in graphics included.
    let host = [
        card("pci:0000:0c:00.0", &[Rocm, Hip, Vulkan], true),
        card("pci:0000:03:00.0", &[Rocm, Hip, Vulkan], false),
        card("pci:0000:04:00.0", &[Rocm, Hip, Vulkan], false),
    ];
    let split = |devices: &[&str]| {
        plan_split(
            LINUX_PACK,
            &placement(devices),
            &host,
            LAYERS,
            SOURCE.as_bytes(),
        )
    };
    let plan = split(&["pci:0000:04:00.0", "pci:0000:03:00.0"]).unwrap();
    assert_eq!(plan.cards, [2, 1]);
    assert_eq!(written(&plan)["gpu"], json!([2, 1]));
    assert_eq!(
        split(&["pci:0000:0c:00.0", "pci:0000:03:00.0"]),
        Err(PlacementRefusal::BackendUnsupported.into())
    );
    assert_eq!(split(&["pci:0000:0c:00.0"]).unwrap().cards, [0]);
}

#[test]
fn one_card_on_a_split_pack_names_only_that_card() {
    let source = r#"{"backend":"hip","gpu":[0,1],"gpu_order":"as_given","layer_split":"18"}"#;
    let plan = plan_split(
        LINUX_PACK,
        &placement(&["pci:0000:05:00.0"]),
        &host(),
        LAYERS,
        source.as_bytes(),
    )
    .unwrap();
    let written: Value = serde_json::from_slice(&plan.write(source.as_bytes()).unwrap()).unwrap();
    assert_eq!(written, json!({ "backend": "hip", "gpu": [2] }));
}

#[test]
fn one_card_on_a_pack_without_the_split_leaves_the_configuration_as_it_is() {
    let apple = [card("apple-gpu", &[EngineBackend::Metal], true)];
    let source = br#"{"exe":"engine","backend":"metal"}"#;
    let plan = plan_split(
        MACOS_PACK,
        &placement(&["apple-gpu"]),
        &apple,
        LAYERS,
        source,
    )
    .unwrap();
    assert_eq!(plan.write(source).unwrap(), source);
}

#[test]
fn every_unsafe_plan_is_refused() {
    use PlacementRefusal::{
        BackendUnsupported, DeviceCount, NoCpuPath, Shards, TensorParallelUnsupported,
        UnknownDevice,
    };
    let radeon = ["pci:0000:03:00.0", "pci:0000:04:00.0"];
    let mut ranks = placement(&radeon);
    ranks.tensor_parallel = Some(2);
    let another_pack = Pack {
        backend: LINUX.backend,
        engine_sha256: LINUX.control.sha256,
    };
    let cases: [(&str, Pack<'_>, Placement, SplitRefusal); 10] = [
        (
            "a card the host does not list",
            LINUX_PACK,
            placement(&["pci:0000:03:00.0", "pci:0000:09:00.0"]),
            UnknownDevice.into(),
        ),
        (
            "cards of two makes",
            LINUX_PACK,
            placement(&["pci:0000:03:00.0", "pci:0000:01:00.0"]),
            BackendUnsupported.into(),
        ),
        (
            "built-in graphics beside a card of its own",
            LINUX_PACK,
            placement(&["pci:0000:03:00.0", "pci:0000:0c:00.0"]),
            BackendUnsupported.into(),
        ),
        (
            "a tensor-parallel count",
            LINUX_PACK,
            ranks,
            TensorParallelUnsupported.into(),
        ),
        (
            "a pack of the same backend without the split",
            another_pack,
            placement(&radeon),
            TensorParallelUnsupported.into(),
        ),
        (
            "a split on the Windows pack",
            WINDOWS_PACK,
            placement(&radeon),
            TensorParallelUnsupported.into(),
        ),
        (
            "a card named twice",
            LINUX_PACK,
            placement(&["pci:0000:03:00.0", "pci:0000:03:00.0"]),
            DeviceCount.into(),
        ),
        ("no card", LINUX_PACK, placement(&[]), NoCpuPath.into()),
        (
            "a run configuration of another backend",
            LINUX_PACK,
            placement(&radeon),
            ServingError::EngineMismatch.into(),
        ),
        (
            "a run configuration that is not an object",
            LINUX_PACK,
            placement(&radeon),
            ServingError::InvalidSettings.into(),
        ),
    ];
    for (name, pack, requested, refusal) in cases {
        let source: &[u8] = match name {
            "a run configuration of another backend" => br#"{"backend":"cuda13"}"#,
            "a run configuration that is not an object" => b"[]",
            _ => SOURCE.as_bytes(),
        };
        assert_eq!(
            plan_split(pack, &requested, &host(), LAYERS, source),
            Err(refusal),
            "{name}"
        );
    }

    let many: Vec<Device> = (0..17)
        .map(|index| {
            card(
                &format!("pci:0000:{index:02x}:00.0"),
                &[EngineBackend::Hip],
                false,
            )
        })
        .collect();
    let all = Placement {
        devices: many.iter().map(|device| device.id.clone()).collect(),
        tensor_parallel: None,
    };
    assert_eq!(
        plan_split(LINUX_PACK, &all, &many, 1024, SOURCE.as_bytes()),
        Err(DeviceCount.into())
    );

    assert_eq!(
        plan_split(
            LINUX_PACK,
            &placement(&radeon),
            &host(),
            5,
            SOURCE.as_bytes()
        ),
        Err(Shards.into())
    );
    assert!(
        plan_split(
            LINUX_PACK,
            &placement(&radeon),
            &host(),
            6,
            SOURCE.as_bytes()
        )
        .is_ok()
    );
}

#[test]
fn a_plan_writes_only_onto_the_source_revision_it_checked() {
    let plan = plan(
        LINUX_PACK,
        &placement(&["pci:0000:03:00.0", "pci:0000:04:00.0"]),
    )
    .unwrap();
    let changed = SOURCE.replace("pack", "another pack");
    assert_eq!(
        plan.write(changed.as_bytes()),
        Err(ServingError::InvalidSettings)
    );
}

#[test]
fn the_named_split_is_two_xtx_on_the_exact_linux_pack_and_waits_for_live_evidence() {
    assert!(LINUX_PACK.splits_layers());
    assert!(!WINDOWS_PACK.splits_layers());
    assert!(!MACOS_PACK.splits_layers());
    let [profile] = SPLIT_PROFILES;
    assert_eq!(
        (
            profile.platform,
            profile.backend,
            profile.card,
            profile.cards
        ),
        ("linux-x86_64", "hip", "RX 7900 XTX", 2)
    );
    assert_eq!(profile.engine_sha256, LINUX.engine.sha256);
    assert_eq!(profile.status, GpuStatus::VerificationPending);
}
