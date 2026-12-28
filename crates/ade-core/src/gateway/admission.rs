//! Select the reservation terms for one supported request before it can be sent.

use crate::{store::StoreError, usage::holds::RequestBounds, wire::usage::UsageMicros};

const INPUT_MARGIN: u64 = 23_970;

#[derive(Clone, Copy)]
pub(super) enum Client {
    ClaudeCode,
    Codex,
}

pub struct PriorUsage<'a> {
    pub model: &'a str,
    pub input: u64,
    pub output: u64,
    // Normalized effective input, including the exact replay of the answer.
    pub replayed_prefix: &'a [u8],
}

pub(super) struct RequestInput<'a> {
    pub(super) model: &'a str,
    pub(super) after_compaction: bool,
    // Absent if a schema, media, or opaque reference prevents counting bytes.
    pub(super) countable: Option<&'a [u8]>,
    pub(super) prior: Option<PriorUsage<'a>>,
}

pub(super) enum VendorCount {
    NotAsked,
    Available(u64),
    #[cfg(test)]
    Unavailable,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Admission {
    Reserve { input: u64, output: u64, cents: u64 },
    CountAtVendor,
    TooLarge,
}

impl Client {
    pub(super) fn input_ceiling(self) -> u64 {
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

    // The caller applies the returned output cap to the same request that was
    // counted. Rates must be for the admitted standard tariff and cache class.
    pub(super) fn admission(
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
                #[cfg(test)]
                VendorCount::Unavailable => return Ok(Admission::TooLarge),
            };
            let counted = match self {
                Self::ClaudeCode => count.saturating_add(INPUT_MARGIN),
                // Responses input counting reports the exact request's tokens.
                // The result cannot authorize the long-context tariff.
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
        if self
            .prior
            .as_ref()
            .is_some_and(|prior| prior.model != self.model)
        {
            return model_window;
        }
        let Some(bytes) = self.countable else {
            return model_window;
        };
        if !self.after_compaction
            && let Some(prior) = &self.prior
            && !prior.replayed_prefix.is_empty()
            && let Some(new) = bytes.strip_prefix(prior.replayed_prefix)
        {
            return prior
                .input
                .saturating_add(prior.output)
                .saturating_add(new.len() as u64)
                .saturating_add(INPUT_MARGIN);
        }
        (bytes.len() as u64).saturating_add(INPUT_MARGIN)
    }
}

#[cfg(test)]
mod tests;
