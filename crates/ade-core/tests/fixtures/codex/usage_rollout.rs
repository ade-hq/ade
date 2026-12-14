use std::path::{Path, PathBuf};

pub(super) const SESSION: &str = "00000000-0000-7000-8000-000000000009";
pub(super) const REPLACEMENT: &str = "00000000-0000-7000-8000-000000000019";
const ROLLOUT: &str = include_str!("rollout.jsonl");

/// Split the recording after its first completed turn.
pub(super) fn turns() -> (&'static str, &'static str) {
    let boundary = ROLLOUT.split_inclusive('\n').take(5).map(str::len).sum();
    ROLLOUT.split_at(boundary)
}

pub(super) fn path(home: &Path, name: &str) -> PathBuf {
    home.join("sessions/2026/12/10")
        .join(format!("rollout-2026-12-10T10-00-00-{name}.jsonl"))
}
