use super::{Admission, Client, PriorUsage, RequestInput, VendorCount};
use crate::wire::usage::UsageMicros;

const ASTRA_WINDOW: u64 = 922_000;

fn astra_short() -> UsageMicros {
    UsageMicros {
        input: 8_000_000,
        cache_read: 400_000,
        cache_write: 20_000_000,
        output: 40_000_000,
    }
}

#[test]
fn changing_model_requires_its_full_window_or_own_vendor_count() {
    let input = vec![b'a'; 100_000];
    let request = RequestInput {
        model: "new-model",
        after_compaction: false,
        countable: Some(&input),
        prior: Some(PriorUsage {
            model: "old-model",
            input: 40_000,
            output: 5_000,
            replayed_prefix: &input,
        }),
    };
    let rates = astra_short();
    assert_eq!(
        Client::Codex
            .admission(&request, ASTRA_WINDOW, None, VendorCount::NotAsked, &rates)
            .unwrap(),
        Admission::CountAtVendor,
        "a prior model's count cannot authorize this request"
    );
    assert_eq!(
        Client::Codex
            .admission(&request, 100_000, None, VendorCount::NotAsked, &rates)
            .unwrap(),
        Admission::Reserve {
            input: 100_000,
            output: 64_000,
            cents: 456
        }
    );
    for (count, expected) in [
        (
            272_000,
            Admission::Reserve {
                input: 272_000,
                output: 64_000,
                cents: 800,
            },
        ),
        (272_001, Admission::TooLarge),
    ] {
        assert_eq!(
            Client::Codex
                .admission(
                    &request,
                    ASTRA_WINDOW,
                    None,
                    VendorCount::Available(count),
                    &rates
                )
                .unwrap(),
            expected
        );
    }

    assert_eq!(
        Client::Codex
            .admission(
                &request,
                ASTRA_WINDOW,
                None,
                VendorCount::Unavailable,
                &rates
            )
            .unwrap(),
        Admission::TooLarge,
        "a failed counter cannot authorize the request"
    );

    // 272,000 at the short 30-minute write rate plus 64,000 output is $5.28.
    let rates = UsageMicros {
        cache_write: 10_000_000,
        ..rates
    };
    assert_eq!(
        Client::Codex
            .admission(
                &request,
                ASTRA_WINDOW,
                None,
                VendorCount::Available(272_000),
                &rates
            )
            .unwrap(),
        Admission::Reserve {
            input: 272_000,
            output: 64_000,
            cents: 528
        }
    );
}

#[test]
fn compaction_discards_the_prior_count_and_prices_the_new_input() {
    let input = vec![b'a'; 249_571];
    let mut request = RequestInput {
        model: "same-model",
        after_compaction: true,
        countable: Some(&input),
        prior: Some(PriorUsage {
            model: "same-model",
            input: 100_000,
            output: 10_000,
            replayed_prefix: &input[..240_000],
        }),
    };
    // New body 249,571 + 23,970 = 273,541. Reusing the old prefix would fit.
    let rates = astra_short();
    assert_eq!(
        Client::Codex
            .admission(&request, ASTRA_WINDOW, None, VendorCount::NotAsked, &rates)
            .unwrap(),
        Admission::CountAtVendor,
        "compaction must use the new input even when old bytes are present"
    );
    assert_eq!(
        Client::Codex
            .admission(
                &request,
                ASTRA_WINDOW,
                None,
                VendorCount::Available(249_571),
                &rates
            )
            .unwrap(),
        Admission::Reserve {
            input: 249_571,
            output: 64_000,
            cents: 756
        }
    );

    request.after_compaction = false;
    assert_eq!(
        Client::Codex
            .admission(
                &request,
                ASTRA_WINDOW,
                Some(1_000),
                VendorCount::NotAsked,
                &rates
            )
            .unwrap(),
        Admission::Reserve {
            input: 143_541,
            output: 1_000,
            cents: 292
        },
        "an exact same-model prefix still uses the previous billed counts plus the margin"
    );
    request.after_compaction = true;

    // The complete $2.43176 hold rounds up once to $2.44.
    let opus = UsageMicros {
        input: 4_000_000,
        cache_read: 400_000,
        cache_write: 8_000_000,
        output: 20_000_000,
    };
    request.countable = Some(&input[..200_000]);
    assert_eq!(
        Client::ClaudeCode
            .admission(&request, 1_000_000, None, VendorCount::NotAsked, &opus)
            .unwrap(),
        Admission::Reserve {
            input: 223_970,
            output: 32_000,
            cents: 244
        }
    );
}

#[test]
fn claude_counts_the_margin_inside_the_ceiling_without_a_known_price_step() {
    let request = RequestInput {
        model: "stand-in-claude",
        after_compaction: false,
        countable: None,
        prior: None,
    };
    let rates = UsageMicros {
        input: 4_000_000,
        cache_read: 400_000,
        cache_write: 8_000_000,
        output: 20_000_000,
    };
    assert_eq!(
        Client::ClaudeCode
            .admission(&request, 1_000_000, None, VendorCount::NotAsked, &rates)
            .unwrap(),
        Admission::CountAtVendor
    );

    for (count, expected) in [
        (
            176_030,
            Admission::Reserve {
                input: 200_000,
                output: 32_000,
                cents: 224,
            },
        ),
        (176_031, Admission::TooLarge),
    ] {
        assert_eq!(
            Client::ClaudeCode
                .admission(
                    &request,
                    1_000_000,
                    None,
                    VendorCount::Available(count),
                    &rates,
                )
                .unwrap(),
            expected,
            "vendor count {count} before the 23,970-token margin"
        );
    }
}
