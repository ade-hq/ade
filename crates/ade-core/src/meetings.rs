#[cfg(test)]
mod tests;

#[cfg(test)]
use std::{io, path::Path};

#[cfg(test)]
struct Import {
    consent: bool,
    tracks: Vec<Input>,
}

#[cfg(test)]
struct Input {
    path: String,
    member_id: Option<String>,
}

#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
struct Speaker {
    member_id: String,
    name: String,
}

#[cfg(test)]
#[derive(Debug)]
struct Segment {
    speaker: Option<Speaker>,
    start_ms: u64,
    end_ms: u64,
    text: String,
}

#[cfg(test)]
fn validate_import(_import: &Import, _roster: &[Speaker]) -> Result<Vec<Option<Speaker>>, ()> {
    Ok(Vec::new())
}

#[cfg(test)]
fn read_segments(
    _json: &[u8],
    _speaker: Option<&Speaker>,
    _duration_ms: u64,
) -> Result<Vec<Segment>, ()> {
    Ok(Vec::new())
}

#[cfg(test)]
fn complete_audio(_directory: &Path, _keep_audio: bool) -> io::Result<()> {
    Ok(())
}
