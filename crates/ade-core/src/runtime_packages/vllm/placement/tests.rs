use super::*;

const GPT_OSS_20B: &[u8] =
    include_bytes!("../../../../tests/fixtures/vllm/gpt-oss-20b-config.json");
const GPT_OSS_120B: &[u8] =
    include_bytes!("../../../../tests/fixtures/vllm/gpt-oss-120b-config.json");
const APRIEL: &[u8] =
    include_bytes!("../../../../tests/fixtures/vllm/apriel-agent-26b-a4b-preview-config.json");

const ROCM_ROW: PlacementRow = PlacementRow {
    backend: EngineBackend::Rocm,
    cpu_fallback: true,
};

fn device(id: &str, backends: &[EngineBackend]) -> Device {
    Device {
        id: id.into(),
        backends: backends.to_vec(),
        name: "Radeon".into(),
        total_bytes: 24 << 30,
        available_bytes: Some(20 << 30),
        unified: false,
    }
}

/// A Radeon pair, an integrated card that runs only Vulkan, and a third Radeon.
fn host() -> Vec<Device> {
    let radeon = [
        EngineBackend::Rocm,
        EngineBackend::Hip,
        EngineBackend::Vulkan,
    ];
    vec![
        device("pci:0000:03:00.0", &radeon),
        device("pci:0000:0c:00.0", &[EngineBackend::Vulkan]),
        device("pci:0000:43:00.0", &radeon),
        device("pci:0000:83:00.0", &radeon),
    ]
}

fn request(devices: &[&str], tensor_parallel: Option<u8>) -> Placement {
    Placement {
        devices: devices.iter().map(|id| (*id).to_owned()).collect(),
        tensor_parallel,
    }
}

fn gpt_oss_20b() -> ModelShape {
    ModelShape::from_config(GPT_OSS_20B).unwrap()
}

#[test]
fn the_pinned_configurations_give_their_attention_shape() {
    let expected = ModelShape {
        attention_heads: 64,
        key_value_heads: Some(8),
    };
    assert_eq!(gpt_oss_20b(), expected);
    assert_eq!(ModelShape::from_config(GPT_OSS_120B).unwrap(), expected);
    // Apriel keeps its language model under `text_config`, as vLLM reads it.
    assert_eq!(
        ModelShape::from_config(APRIEL).unwrap(),
        ModelShape {
            attention_heads: 16,
            key_value_heads: Some(8),
        }
    );
    for config in [&b"not json"[..], b"{}", b"{\"num_attention_heads\": 0}"] {
        assert_eq!(
            ModelShape::from_config(config),
            Err(ServingError::InvalidSettings)
        );
    }
}

#[test]
fn two_cards_launch_with_their_ordinals_in_rank_order() {
    let checked = check_placement(
        &request(&["pci:0000:83:00.0", "pci:0000:03:00.0"], Some(2)),
        ROCM_ROW,
        &host(),
        gpt_oss_20b(),
    )
    .unwrap();
    assert_eq!(checked.tensor_parallel.ranks(), 2);
    // The Vulkan-only card is not a ROCm card, so the third Radeon is ROCm ordinal 2.
    assert_eq!(checked.mask, DeviceMask::Cards(vec![2, 0]));
}

#[test]
fn an_id_missing_from_the_host_is_an_unknown_device() {
    assert_eq!(
        check_placement(
            &request(&["pci:0000:03:00.0", "pci:0000:99:00.0"], Some(2)),
            ROCM_ROW,
            &host(),
            gpt_oss_20b(),
        ),
        Err(PlacementRefusal::UnknownDevice)
    );
}

#[test]
fn a_card_without_the_row_backend_is_refused() {
    assert_eq!(
        check_placement(
            &request(&["pci:0000:03:00.0", "pci:0000:0c:00.0"], Some(2)),
            ROCM_ROW,
            &host(),
            gpt_oss_20b(),
        ),
        Err(PlacementRefusal::BackendUnsupported)
    );
}

#[test]
fn a_backend_without_tensor_parallel_takes_one_card() {
    let metal = PlacementRow {
        backend: EngineBackend::Metal,
        cpu_fallback: false,
    };
    let apple = [device("apple-gpu", &[EngineBackend::Metal]), {
        let mut second = device("apple-gpu-2", &[EngineBackend::Metal]);
        second.unified = true;
        second
    }];
    assert_eq!(
        TensorParallelCapability::of(EngineBackend::Metal),
        TensorParallelCapability::Unsupported
    );
    assert_eq!(
        check_placement(
            &request(&["apple-gpu", "apple-gpu-2"], None),
            metal,
            &apple,
            gpt_oss_20b(),
        ),
        Err(PlacementRefusal::TensorParallelUnsupported)
    );
    let one =
        check_placement(&request(&["apple-gpu"], None), metal, &apple, gpt_oss_20b()).unwrap();
    assert_eq!(one.tensor_parallel, TensorParallel::ONE);
}

#[test]
fn a_device_count_other_than_tensor_parallel_is_refused() {
    let cards = ["pci:0000:03:00.0", "pci:0000:43:00.0"];
    for tensor_parallel in [None, Some(1), Some(4)] {
        assert_eq!(
            check_placement(
                &request(&cards, tensor_parallel),
                ROCM_ROW,
                &host(),
                gpt_oss_20b()
            ),
            Err(PlacementRefusal::DeviceCount)
        );
    }
    // A card named twice is one card, not two ranks.
    assert_eq!(
        check_placement(
            &request(&["pci:0000:03:00.0", "pci:0000:03:00.0"], Some(2)),
            ROCM_ROW,
            &host(),
            gpt_oss_20b(),
        ),
        Err(PlacementRefusal::DeviceCount)
    );
}

#[test]
fn the_cpu_path_needs_a_row_with_cpu_fallback() {
    let checked = check_placement(&request(&[], None), ROCM_ROW, &host(), gpt_oss_20b()).unwrap();
    assert_eq!(checked.mask, DeviceMask::Cpu);
    assert_eq!(checked.tensor_parallel, TensorParallel::ONE);
    let no_cpu = PlacementRow {
        backend: EngineBackend::Rocm,
        cpu_fallback: false,
    };
    assert_eq!(
        check_placement(&request(&[], None), no_cpu, &host(), gpt_oss_20b()),
        Err(PlacementRefusal::NoCpuPath)
    );
}

#[test]
fn a_model_that_cannot_split_into_the_ranks_is_refused_by_shards() {
    let three = ["pci:0000:03:00.0", "pci:0000:43:00.0", "pci:0000:83:00.0"];
    for config in [GPT_OSS_20B, GPT_OSS_120B, APRIEL] {
        let model = ModelShape::from_config(config).unwrap();
        assert_eq!(
            check_placement(&request(&three, Some(3)), ROCM_ROW, &host(), model),
            Err(PlacementRefusal::Shards)
        );
        assert!(model.splits_into(TensorParallel::new(2).unwrap()));
    }
    // Sixteen ranks split the 64 heads of GPT-OSS, and copy each of its 8 key-value heads twice.
    assert!(gpt_oss_20b().splits_into(TensorParallel::new(16).unwrap()));
    // Twelve ranks divide neither 8 key-value heads nor are a multiple of them.
    let uneven = ModelShape {
        attention_heads: 48,
        key_value_heads: Some(8),
    };
    assert!(!uneven.splits_into(TensorParallel::new(12).unwrap()));
}

#[test]
fn tensor_parallel_holds_one_to_sixteen_ranks() {
    assert_eq!(TensorParallel::new(0), None);
    assert_eq!(TensorParallel::new(17), None);
    assert_eq!(TensorParallel::new(16).unwrap().ranks(), 16);
    assert_eq!(TensorParallel::ONE.ranks(), 1);
}
