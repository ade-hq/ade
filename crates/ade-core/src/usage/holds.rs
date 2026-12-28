//! Bounds for a priced line of work. A caller may use these prices only with
//! the matching client launch settings and with attributed usage for each helper.

use crate::{
    store::{StoreError, spending::response_cents},
    wire::{accounts::AccountClient, agents::AdapterTokens, usage::UsageMicros},
};

const TOOL_INPUT_MARGIN: u64 = 30_000;

#[derive(Debug, Clone, Copy)]
pub(crate) struct RequestBounds {
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    /// After a recorded response, Claude may already have another on its way.
    pub(crate) continuing_responses: u64,
}

impl RequestBounds {
    pub(crate) fn for_client(client: AccountClient) -> Option<Self> {
        match client {
            AccountClient::ClaudeCode => Some(Self {
                input_tokens: 200_000,
                output_tokens: 32_000,
                continuing_responses: 2,
            }),
            AccountClient::Codex => Some(Self {
                input_tokens: 272_000,
                output_tokens: 128_000,
                continuing_responses: 1,
            }),
            _ => None,
        }
    }

    /// Charge all prompt tokens at the dearest of input, cache read and cache
    /// write. The next request's cache state is unknown when the hold is made.
    pub(crate) fn reserve_cents(
        self,
        upper: &UsageMicros,
        last_response: Option<&AdapterTokens>,
    ) -> Result<u64, StoreError> {
        let input_tokens = last_response.map_or(self.input_tokens, |tokens| {
            tokens
                .input_tokens
                .saturating_add(tokens.cache_read_tokens)
                .saturating_add(tokens.cache_write_tokens)
                .saturating_add(TOOL_INPUT_MARGIN)
                .min(self.input_tokens)
        });
        let prompt = upper.input.max(upper.cache_read).max(upper.cache_write);
        let tokens = AdapterTokens {
            input_tokens,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            output_tokens: self.output_tokens,
            reasoning_tokens: None,
        };
        let one_response = response_cents(
            &tokens,
            &UsageMicros {
                input: prompt,
                ..upper.clone()
            },
        )?;
        let responses = if last_response.is_some() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_books_one_largest_answer_at_launch_then_two_with_the_tool_margin() {
        let bounds = RequestBounds::for_client(AccountClient::ClaudeCode).unwrap();
        let upper = UsageMicros {
            input: 4_000_000,
            cache_write: 5_000_000,
            cache_read: 200_000,
            output: 20_000_000,
        };
        // 200,000 at $5/M and 32,000 at $20/M.
        assert_eq!(bounds.reserve_cents(&upper, None).unwrap(), 164);
        let reported = AdapterTokens {
            input_tokens: 7_000,
            cache_read_tokens: 5_000,
            cache_write_tokens: 1_000,
            output_tokens: 2_000,
            reasoning_tokens: None,
        };
        // 43,000 at $5/M and 32,000 at $20/M round up to 86 cents per response.
        assert_eq!(bounds.reserve_cents(&upper, Some(&reported)).unwrap(), 172);
        let large = AdapterTokens {
            input_tokens: u64::MAX,
            ..reported
        };
        assert_eq!(bounds.reserve_cents(&upper, Some(&large)).unwrap(), 328);
    }

    #[test]
    fn codex_reserves_at_its_dearest_cache_price_and_keeps_one_answer() {
        let bounds = RequestBounds::for_client(AccountClient::Codex).unwrap();
        let upper = UsageMicros {
            input: 8_000_000,
            cache_write: 20_000_000,
            cache_read: 400_000,
            output: 40_000_000,
        };
        // 272,000 at $20/M and 128,000 at $40/M.
        assert_eq!(bounds.reserve_cents(&upper, None).unwrap(), 1056);
        let reported = AdapterTokens {
            input_tokens: 30_000,
            cache_read_tokens: 40_000,
            cache_write_tokens: 0,
            output_tokens: 1_000,
            reasoning_tokens: Some(800),
        };
        // 100,000 at $20/M and 128,000 at $40/M.
        assert_eq!(bounds.reserve_cents(&upper, Some(&reported)).unwrap(), 712);
    }
}
