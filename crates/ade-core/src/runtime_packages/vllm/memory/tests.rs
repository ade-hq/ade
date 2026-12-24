use super::*;

const GPT_OSS_20B: &[u8] =
    include_bytes!("../../../../tests/fixtures/vllm/gpt-oss-20b-config.json");
const GPT_OSS_120B: &[u8] =
    include_bytes!("../../../../tests/fixtures/vllm/gpt-oss-120b-config.json");
const APRIEL: &[u8] =
    include_bytes!("../../../../tests/fixtures/vllm/apriel-agent-26b-a4b-preview-config.json");

const FIRST: &str = "pci:0000:03:00.0";
const SECOND: &str = "pci:0000:43:00.0";

fn card(id: &str, total_bytes: u64, available_bytes: u64, may_have_screen: bool) -> CardMemory {
    CardMemory {
        id: id.into(),
        driver: CardDriver::Amdgpu,
        memory: Some(GpuMemory {
            total_bytes,
            available_bytes,
        }),
        may_have_screen,
    }
}

/// The share for a launch on all of `cards`.
fn share(cards: &[CardMemory], needed: u64) -> Result<String, ServingError> {
    let devices: Vec<_> = cards.iter().map(|card| card.id.clone()).collect();
    launch_share(&devices, cards, needed).map(|share| share.to_string())
}

fn shortage(card: &CardMemory, required: u64) -> ServingError {
    let memory = card.memory.unwrap();
    ServingError::GpuMemoryShortage {
        device: card.id.clone(),
        required,
        required_is_estimate: true,
        available: memory.available_bytes,
        total: memory.total_bytes,
    }
}

#[test]
fn the_share_leaves_four_gib_on_a_card_with_a_screen_and_one_on_a_card_without() {
    // A 24 GB Radeon beside a desktop. The exact shares are 0.70466 and 0.82974.
    let radeon = |may_have_screen| card(FIRST, 25_753_026_560, 22_979_166_208, may_have_screen);
    assert_eq!(share(&[radeon(true)], GIB).unwrap(), "0.7046");
    assert_eq!(share(&[radeon(false)], GIB).unwrap(), "0.8297");
}

#[test]
fn two_unequal_cards_take_the_smaller_share() {
    let desktop = card(FIRST, 24 * GIB, 22 * GIB, true);
    let free = card(SECOND, 24 * GIB, 24 * GIB, false);
    assert_eq!(share(std::slice::from_ref(&free), GIB).unwrap(), "0.9375");
    assert_eq!(
        share(&[desktop.clone(), free.clone()], GIB).unwrap(),
        "0.7291"
    );
    assert_eq!(share(&[free, desktop], GIB).unwrap(), "0.7291");
}

#[test]
fn the_larger_card_has_to_offer_the_share_that_the_smaller_one_needs() {
    // 13 GiB on a 16 GiB card take 12.5 / 16 of it beside the 0.5 GiB. The same part of 24 GiB,
    // with 4.5 GiB beside it, is 23.25 GiB.
    let needed = 13 * GIB;
    let required = 23 * GIB + GIB / 4;
    let small = card(SECOND, 16 * GIB, 16 * GIB, false);
    let large = |free| card(FIRST, 24 * GIB, free, true);
    assert_eq!(
        share(&[large(required), small.clone()], needed).unwrap(),
        "0.7812"
    );
    // Each card alone has room for the need.
    let large = large(22 * GIB);
    assert!(share(std::slice::from_ref(&large), needed).is_ok());
    assert!(share(std::slice::from_ref(&small), needed).is_ok());
    assert_eq!(
        share(&[large.clone(), small], needed),
        Err(shortage(&large, required))
    );
}

#[test]
fn one_byte_too_little_free_memory_is_refused_with_both_numbers() {
    let needed = 10 * GIB;
    // Beside the need: 4 GiB for a screen, else 1 GiB or vLLM's own margin on that driver.
    for (driver, may_have_screen, free) in [
        (CardDriver::Amdgpu, true, 14 * GIB),
        (CardDriver::Amdgpu, false, 13 * GIB),
        (CardDriver::Nvidia, true, 14 * GIB),
        (CardDriver::Nvidia, false, 11 * GIB),
    ] {
        let mut one = card(FIRST, 24 * GIB, free, may_have_screen);
        one.driver = driver;
        assert!(share(std::slice::from_ref(&one), needed).is_ok());
        one.memory.as_mut().unwrap().available_bytes -= 1;
        assert_eq!(
            share(std::slice::from_ref(&one), needed),
            Err(shortage(&one, free))
        );
    }

    // The card that lacks the most is named, with the amount marked as an estimate.
    let short = card(FIRST, 24 * GIB, 13 * GIB, true);
    let shorter = card(SECOND, 24 * GIB, 11 * GIB, false);
    let refusal = share(&[short, shorter.clone()], needed).unwrap_err();
    assert_eq!(refusal, shortage(&shorter, 13 * GIB));
    assert_eq!(
        serde_json::to_value(refusal).unwrap(),
        serde_json::json!({
            "code": "gpu_memory_shortage",
            "device": SECOND,
            "required": 13 * GIB,
            "required_is_estimate": true,
            "available": 11 * GIB,
            "total": 24 * GIB,
        })
    );
}

#[test]
fn a_card_without_a_reading_is_refused() {
    let read = card(FIRST, 24 * GIB, 24 * GIB, false);
    let mut unread = card(SECOND, 0, 0, false);
    unread.memory = None;
    let unknown = ServingError::GpuMemoryUnknown {
        device: SECOND.into(),
    };
    let devices = [FIRST.to_owned(), SECOND.to_owned()];
    for cards in [vec![read.clone(), unread], vec![read]] {
        assert_eq!(launch_share(&devices, &cards, GIB), Err(unknown.clone()));
        assert_eq!(check_total(&devices, &cards, GIB), Err(unknown.clone()));
    }
}

#[test]
fn a_model_over_the_total_memory_is_refused_whatever_is_free_now() {
    let devices = [FIRST.to_owned()];
    let cards = [card(FIRST, 24 * GIB, 0, true)];
    assert_eq!(check_total(&devices, &cards, 20 * GIB), Ok(()));
    assert_eq!(
        check_total(&devices, &cards, 20 * GIB + 1),
        Err(shortage(&cards[0], 24 * GIB + 1))
    );
}

#[test]
fn the_need_holds_the_weights_the_cache_of_4096_tokens_and_the_working_memory() {
    for (config, weights_bytes, expected) in [
        (
            GPT_OSS_20B,
            13_761_316_904,
            [18_257_610_792, 11_276_289_044, 5_180_215_427],
        ),
        (
            GPT_OSS_120B,
            65_248_893_184,
            [69_845_850_368, 37_070_408_832, 8_410_771_856],
        ),
        (
            APRIEL,
            51_612_009_916,
            [56_913_610_172, 30_604_288_734, 7_646_547_036],
        ),
    ] {
        let model = ModelMemory {
            weights_bytes,
            cache: CacheShape::from_config(config).unwrap(),
        };
        // Sixteen ranks share eight key-value heads, so each holds a whole one.
        assert_eq!(
            [1, 2, 16].map(|ranks| model.needed_per_card(ranks)),
            expected
        );
    }
}

#[test]
fn a_model_folder_gives_the_size_of_its_weights_and_its_cache_shape() {
    let folder = tempfile::tempdir().unwrap();
    let read = || ModelMemory::read(folder.path());
    let write = |name: &str, bytes: &[u8]| fs::write(folder.path().join(name), bytes).unwrap();
    assert_eq!(read(), Err(ServingError::InvalidSettings));
    // Without `head_dim` and `num_key_value_heads`, as in older configurations.
    write(
        "config.json",
        br#"{"num_hidden_layers": 2, "num_attention_heads": 4, "hidden_size": 32}"#,
    );
    write("tokenizer.json", &[0; 100]);
    assert_eq!(read(), Err(ServingError::InvalidSettings));
    write("model-00001-of-00002.safetensors", &[0; 10]);
    write("model-00002-of-00002.safetensors", &[0; 5]);
    assert_eq!(
        read(),
        Ok(ModelMemory {
            weights_bytes: 15,
            cache: CacheShape {
                layers: 2,
                key_value_heads: 4,
                head_dimension: 8,
            },
        })
    );
    write(
        "config.json",
        br#"{"num_hidden_layers": 2, "num_attention_heads": 4}"#,
    );
    assert_eq!(read(), Err(ServingError::InvalidSettings));
}
