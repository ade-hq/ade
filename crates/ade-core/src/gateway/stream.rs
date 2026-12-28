//! Usage observations for one upstream request. Only a final usage record can
//! settle its reservation.

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pending {
    use crate::wire::agents::AdapterTokens;

    pub(super) enum Provider {
        Anthropic,
        OpenAi,
    }

    pub(super) struct Usage;

    impl Usage {
        pub(super) fn new(_provider: Provider) -> Self {
            Self
        }

        pub(super) fn push(&mut self, _bytes: &[u8]) {}

        pub(super) fn final_tokens(&self) -> Option<AdapterTokens> {
            None
        }
    }
}
