//! Select the reservation terms for one supported request before it can be sent.

use crate::{store::StoreError, usage::holds::RequestBounds, wire::usage::UsageMicros};

const INPUT_MARGIN: u64 = 23_970;

#[derive(Clone, Copy)]
enum Client {
    ClaudeCode,
    Codex,
}

struct PriorUsage<'a> {
    model: &'a str,
    input: u64,
    output: u64,
    // Normalized effective input, including the exact replay of the answer.
    replayed_prefix: &'a [u8],
}

struct RequestInput<'a> {
    model: &'a str,
    after_compaction: bool,
    // Absent if a schema, media, or opaque reference prevents counting bytes.
    countable: Option<&'a [u8]>,
    prior: Option<PriorUsage<'a>>,
}

enum VendorCount {
    NotAsked,
    Available(u64),
    Unavailable,
}

#[derive(Debug, Eq, PartialEq)]
enum Admission {
    Reserve { input: u64, output: u64, cents: u64 },
    CountAtVendor,
    TooLarge,
}

impl Client {
    fn input_ceiling(self) -> u64 {
        match self {
            Self::ClaudeCode => 200_000 + INPUT_MARGIN,
            Self::Codex => 272_000,
        }
    }

    fn output_cap(self) -> u64 {
        match self {
            Self::ClaudeCode => 32_000,
            Self::Codex => 64_000,
        }
    }

    fn admission(
        self,
        request: &RequestInput<'_>,
        model_window: u64,
        output: Option<u64>,
        vendor_count: VendorCount,
        rates: &UsageMicros,
    ) -> Result<Admission, StoreError> {
        let estimate = request.input_estimate(model_window);
        let input = if estimate <= self.input_ceiling() {
            estimate
        } else {
            let count = match vendor_count {
                VendorCount::NotAsked => return Ok(Admission::CountAtVendor),
                VendorCount::Available(count) => count,
                VendorCount::Unavailable => return Ok(Admission::TooLarge),
            };
            let counted = match self {
                Self::ClaudeCode => count.saturating_add(INPUT_MARGIN),
                Self::Codex => count,
            };
            if counted > self.input_ceiling() {
                return Ok(Admission::TooLarge);
            }
            counted
        };
        let output = output.unwrap_or(self.output_cap()).min(self.output_cap());
        let cents = RequestBounds {
            input_tokens: input,
            output_tokens: output,
            continuing_responses: 1,
        }
        .reserve_cents(rates, false)?;
        Ok(Admission::Reserve {
            input,
            output,
            cents,
        })
    }
}

impl RequestInput<'_> {
    fn input_estimate(&self, model_window: u64) -> u64 {
        let Some(bytes) = self.countable else {
            return model_window;
        };
        if let Some(prior) = &self.prior {
            if let Some(new) = bytes.strip_prefix(prior.replayed_prefix) {
                return prior
                    .input
                    .saturating_add(prior.output)
                    .saturating_add(new.len() as u64)
                    .saturating_add(INPUT_MARGIN);
            }
        }
        (bytes.len() as u64).saturating_add(INPUT_MARGIN)
    }
}

#[cfg(test)]
mod tests;
