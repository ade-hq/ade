use std::fmt;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fault {
    Unavailable,
    Runtime,
    DiskShortage { required: u64, available: u64 },
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

pub(super) struct Ollama;

impl Ollama {
    pub(super) fn new(_endpoint: String) -> Self {
        Self
    }

    pub(super) async fn probe(&self) -> Result<(String, Vec<String>), Fault> {
        Err(Fault::Unavailable)
    }

    pub(super) async fn pull(
        &self,
        _tag: &str,
        _required: u64,
        _available: u64,
        _progress: impl FnMut(u64, u64),
    ) -> Result<(), Fault> {
        Err(Fault::Runtime)
    }
}

#[cfg(test)]
mod tests;
