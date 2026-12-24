use super::*;
use crate::runtime_packages::vllm::{memory::launch_share, placement::TensorParallel};
use ade_platform::{CardDriver, CardMemory, GpuMemory};

const MODELS: &[u8] = include_bytes!("../../../../tests/fixtures/vllm/models.json");

fn profile(placement: CheckedPlacement, tool_parser: Option<ToolParser>) -> LaunchProfile<'static> {
    LaunchProfile {
        model_directory: Path::new("/models/gpt-oss-20b"),
        served_name: "gpt-oss-20b",
        port: 41_234,
        placement,
        memory: None,
        tool_parser,
    }
}

fn two_cards() -> CheckedPlacement {
    CheckedPlacement {
        tensor_parallel: TensorParallel::new(2).unwrap(),
        mask: DeviceMask::Cards(vec![2, 0]),
    }
}

#[test]
fn the_arguments_serve_the_model_on_loopback_with_its_ranks_and_tool_parser() {
    let arguments = profile(
        two_cards(),
        ToolParser::for_architecture("GptOssForCausalLM"),
    )
    .arguments();
    let expected: Vec<OsString> = [
        "serve",
        "/models/gpt-oss-20b",
        "--served-model-name",
        "gpt-oss-20b",
        "--host",
        "127.0.0.1",
        "--port",
        "41234",
        "--tensor-parallel-size",
        "2",
        "--enable-auto-tool-choice",
        "--tool-call-parser",
        "openai",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    assert_eq!(arguments, expected);
}

#[test]
fn a_share_of_the_cards_comes_with_the_longest_context_that_fits() {
    const GIB: u64 = 1024 * 1024 * 1024;
    let card = CardMemory {
        id: "pci:0000:03:00.0".into(),
        driver: CardDriver::Amdgpu,
        memory: Some(GpuMemory {
            total_bytes: 24 * GIB,
            available_bytes: 22 * GIB,
        }),
        may_have_screen: true,
    };
    let without = profile(two_cards(), None);
    let mut with = without.clone();
    let devices = std::slice::from_ref(&card.id);
    let share = launch_share(devices, std::slice::from_ref(&card), GIB);
    with.memory = Some(share.unwrap());
    let added = with.arguments().split_off(without.arguments().len());
    assert_eq!(
        added,
        [
            "--gpu-memory-utilization",
            "0.7291",
            "--max-model-len",
            "auto"
        ]
    );
}

#[test]
fn the_context_length_is_the_one_the_server_lists_for_the_model() {
    assert_eq!(context_tokens(MODELS, "gpt-oss-20b"), Some(131_072));
    assert_eq!(context_tokens(MODELS, "gpt-oss-120b"), None);
    assert_eq!(
        context_tokens(br#"{"data": [{"id": "gpt-oss-20b"}]}"#, "gpt-oss-20b"),
        None
    );
}

#[test]
fn a_model_without_a_known_tool_parser_is_served_without_tool_calls() {
    assert_eq!(
        ToolParser::for_architecture("Gemma4ForConditionalGeneration"),
        None
    );
    let arguments = profile(two_cards(), None).arguments();
    assert!(
        !arguments
            .iter()
            .any(|argument| argument == "--enable-auto-tool-choice")
    );
    assert!(
        !arguments
            .iter()
            .any(|argument| argument == "--tool-call-parser")
    );
}

#[test]
fn the_device_mask_shows_exactly_the_chosen_cards_in_rank_order() {
    let environment = profile(two_cards(), None).environment();
    for name in MASK_VARIABLES {
        assert!(
            environment.set.contains(&(name, "2,0".to_owned())),
            "{name}"
        );
    }
    assert_eq!(
        environment.removed,
        ["ROCR_VISIBLE_DEVICES", "VLLM_TARGET_DEVICE"]
    );
    assert!(
        !environment
            .set
            .iter()
            .any(|(name, _)| *name == "VLLM_TARGET_DEVICE")
    );
    for (name, value) in FIXED_VARIABLES {
        assert!(
            environment.set.contains(&(name, value.to_owned())),
            "{name}"
        );
    }
}

#[test]
fn the_cpu_path_hides_every_card() {
    let cpu = CheckedPlacement {
        tensor_parallel: TensorParallel::ONE,
        mask: DeviceMask::Cpu,
    };
    let environment = profile(cpu, None).environment();
    for (name, value) in [
        ("VLLM_TARGET_DEVICE", "cpu"),
        ("HIP_VISIBLE_DEVICES", ""),
        ("CUDA_VISIBLE_DEVICES", ""),
        ("ROCR_VISIBLE_DEVICES", ""),
    ] {
        let values: Vec<&str> = environment
            .set
            .iter()
            .filter(|(set, _)| *set == name)
            .map(|(_, set)| set.as_str())
            .collect();
        assert_eq!(values, [value], "{name}");
    }
    assert!(environment.removed.is_empty());
}

#[test]
fn a_reply_that_lists_the_served_name_is_ready() {
    assert_eq!(readiness(MODELS, "gpt-oss-20b"), Ok(ModelReadiness::Ready));
    assert_eq!(
        readiness(br#"{"object":"list","data":[]}"#, "gpt-oss-20b"),
        Ok(ModelReadiness::Unknown)
    );
}

#[test]
fn a_server_of_another_model_is_not_serving() {
    assert_eq!(
        readiness(MODELS, "gpt-oss-120b"),
        Err(ServingError::NotServing)
    );
}

#[test]
fn a_reply_that_is_not_a_model_list_is_a_request_error() {
    for reply in [&b"<html>"[..], b"{\"data\": null}"] {
        assert_eq!(readiness(reply, "gpt-oss-20b"), Err(ServingError::Request));
    }
}

#[test]
fn a_model_list_over_the_size_limit_is_a_request_error() {
    // A valid list that names the served model, padded with spaces, so only the limit refuses it.
    let padded = |length: usize| {
        let mut reply = MODELS.to_vec();
        reply.resize(length, b' ');
        reply
    };
    assert_eq!(
        readiness(&padded(MODELS_LIMIT), "gpt-oss-20b"),
        Ok(ModelReadiness::Ready)
    );
    assert_eq!(
        readiness(&padded(MODELS_LIMIT + 1), "gpt-oss-20b"),
        Err(ServingError::Request)
    );
}
