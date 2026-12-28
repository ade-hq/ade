//! An upper-priced reservation for the full billable window of a model.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    store::{StoreError, spending::response_cents},
    wire::{agents::AdapterTokens, usage::UsageMicros},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RequestBounds {
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    /// After a recorded response, Claude may already have another on its way.
    pub(crate) continuing_responses: u64,
}

impl RequestBounds {
    /// Charge the full prompt at the dearest input rate, since any of it
    /// might be written to cache. The caller supplies the proved model window.
    pub(crate) fn reserve_cents(
        self,
        upper: &UsageMicros,
        continuing: bool,
    ) -> Result<u64, StoreError> {
        let tokens = AdapterTokens {
            input_tokens: self.input_tokens,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            output_tokens: self.output_tokens,
            reasoning_tokens: None,
        };
        let one_response = response_cents(
            &tokens,
            &UsageMicros {
                input: upper.input.max(upper.cache_read).max(upper.cache_write),
                ..upper.clone()
            },
        )?;
        let responses = if continuing {
            self.continuing_responses
        } else {
            1
        };
        one_response
            .checked_mul(responses)
            .ok_or(StoreError::InvalidData(
                "spending reservation exceeds integer range",
            ))
    }
}

/// The proved terms for a launched model, kept with the generation so its
/// final drain can price records after the core restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PricedResponses {
    pub(crate) models: BTreeMap<String, PricedModel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PricedModel {
    pub(crate) bounds: RequestBounds,
    pub(crate) rates: UsageMicros,
    pub(crate) long: Option<LongContextPrice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LongContextPrice {
    pub(crate) above_input_tokens: u64,
    pub(crate) rates: UsageMicros,
}

impl PricedModel {
    pub(crate) fn charge_cents(&self, tokens: &AdapterTokens) -> Result<u64, StoreError> {
        let input = u128::from(tokens.input_tokens)
            + u128::from(tokens.cache_read_tokens)
            + u128::from(tokens.cache_write_tokens);
        let rates = self
            .long
            .as_ref()
            .filter(|long| input > u128::from(long.above_input_tokens))
            .map_or(&self.rates, |long| &long.rates);
        response_cents(tokens, rates)
    }

    pub(crate) fn hold_cents(&self, continuing: bool) -> Result<u64, StoreError> {
        let rates = self
            .long
            .as_ref()
            .filter(|long| self.bounds.input_tokens > long.above_input_tokens)
            .map_or(&self.rates, |long| &long.rates);
        self.bounds.reserve_cents(rates, continuing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_books_one_full_response_at_launch_and_two_while_continuing() {
        let bounds = RequestBounds {
            input_tokens: 200_000,
            output_tokens: 32_000,
            continuing_responses: 2,
        };
        let upper = UsageMicros {
            input: 4_000_000,
            cache_write: 8_000_000,
            cache_read: 400_000,
            output: 20_000_000,
        };
        // 200,000 at $8/M and 32,000 at $20/M cost 224 cents per response.
        assert_eq!(bounds.reserve_cents(&upper, false).unwrap(), 224);
        assert_eq!(bounds.reserve_cents(&upper, true).unwrap(), 448);
    }

    #[test]
    fn codex_books_one_full_response_at_its_dearest_input_rate() {
        let bounds = RequestBounds {
            input_tokens: 922_000,
            output_tokens: 128_000,
            continuing_responses: 1,
        };
        let upper = UsageMicros {
            input: 16_000_000,
            cache_write: 40_000_000,
            cache_read: 800_000,
            output: 60_000_000,
        };
        // 922,000 at $40/M and 128,000 at $60/M cost 4,456 cents.
        assert_eq!(bounds.reserve_cents(&upper, false).unwrap(), 4456);
        assert_eq!(bounds.reserve_cents(&upper, true).unwrap(), 4456);
    }
}
